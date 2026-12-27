//! Worker execution for this package's job kinds. Each kind follows its SQLite runner arm in
//! `jobs::execute_job_with_shutdown`: the same inputs (read from the SurrealDB store), output
//! layout, progress points, job-log events, cancellation and failure text.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{
    CleanVocalsParams, DummySleepParams, ExperimentalRenderParams, TtsPreviewParams, CLEAN_VOCALS_JOB_KIND,
    DUMMY_JOB_KIND, EXPERIMENTAL_RENDER_JOB_KIND, INSTALL_PHASE2_JOB_KIND, TTS_NEURAL_JOB_KIND,
    TTS_PREVIEW_JOB_KIND,
};
use crate::jobs::{self, dub_media, CommandRunError, SpeakerRenderSettings};
use crate::paths::AppPaths;
use crate::speakers::ItemSpeakerSetting;
use crate::subtitle_tracks::SubtitleTrackRow;
use crate::subtitles::SubtitleDocument;
use crate::surreal_desktop_asr::{attempt_binding, check_canceled, safe_item_directory_name};
use crate::surreal_desktop_dub::{DesktopDubArtifact, DesktopDubArtifactFile};
use crate::surreal_desktop_localization::{identifier_binding, localization_owned_directory, localization_profile_file};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::{cmd, tools, EngineError, Result};

const TTS_PYTTSX3_SCRIPT: &str = include_str!("tts_pyttsx3_v1.py");
const TTS_NEURAL_SCRIPT: &str = include_str!("tts_neural_local_v1.py");

const PUBLISH: &str = r#"
BEGIN TRANSACTION;
LET $job = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
IF $job.status = 'running' AND $job.type = $kind AND $job.attempt_no = $attempt
    AND $job.trial_claim_nonce = $claim_nonce AND $ticket.attempt_no = $attempt {
    UPDATE $job SET status='succeeded', progress=1.0, error=NULL, finished_at_ms=$now,
        trial_claim_nonce=NULL, dub_artifact=IF $artifact = NULL { dub_artifact } ELSE { $vv_artifact($artifact) }
        RETURN NONE;
};
COMMIT TRANSACTION;
SELECT VALUE vv_id FROM $job WHERE status='succeeded' AND finished_at_ms=$now;
"#;

// `trial_attempt_running`, for the external-command cancel probe.
const ATTEMPT_RUNNING: &str = r#"
SELECT vv_id FROM type::record('job', $id) WHERE status = 'running'
    AND attempt_no = $attempt AND type = $kind AND trial_claim_nonce = $claim_nonce
    AND type::record('trial_worker_ticket', $id).attempt_no = $attempt;
"#;

const SEPARATION_ARTIFACT: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE dub_artifact FROM job WHERE item_id=$item_id AND status='succeeded'
    AND dub_artifact.kind='background' AND dub_artifact.backend=$backend
    ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 1;
"#;

/// A finished attempt of one of this package's kinds, committed by `finish_desktop_job_type`.
pub(crate) struct DesktopJobTypePublication {
    /// Experimental renders record their manifest as a `render` artifact for the native mix.
    artifact: Option<DesktopDubArtifact>,
}

impl DesktopJobTypePublication {
    pub(super) fn plain() -> Self {
        Self { artifact: None }
    }
}

/// The SQLite job runner's command runner with the worker's cancellation in place of its SQLite
/// status poll.
pub(super) fn run_command(
    paths: &AppPaths, command: &mut std::process::Command, timeout_secs: u64, canceled: &dyn Fn() -> bool,
) -> std::result::Result<std::process::Output, CommandRunError> {
    jobs::run_command_output_with_control_inner(paths, command, None, timeout_secs, false, Some(canceled))
}

impl SurrealTrial {
    pub(crate) fn prepare_desktop_job_type(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &impl Fn() -> bool,
    ) -> Result<DesktopJobTypePublication> {
        // As the SQLite runner does for every job: tool commands started through
        // `external_command_cancel_requested` (pack installs, probes) stop when this attempt is canceled.
        let probe_store = self.clone();
        let attempt = json!({"id": work.id, "attempt": work.attempt, "kind": work.kind, "claim_nonce": work.claim_nonce});
        let _cancel_scope = jobs::CurrentJobExecutionGuard::enter_with_cancel_probe(
            paths.clone(), work.id.clone(),
            Box::new(move || probe_store.query(ATTEMPT_RUNNING, attempt.clone())
                .is_ok_and(|rows| rows.first().and_then(Value::as_array).is_some_and(|rows| rows.is_empty()))),
        );
        let result = match self.run_desktop_job_type(work, paths, canceled) {
            // A step that failed because the attempt was canceled under it ends as canceled.
            Err(error) if !matches!(error, EngineError::JobInterruptedByShutdown)
                && (canceled() || matches!(self.trial_attempt_running(work), Ok(false))) => {
                Err(EngineError::JobInterruptedByShutdown)
            }
            result => result,
        };
        if matches!(result, Err(EngineError::JobInterruptedByShutdown)) {
            let _ = jobs::log_line(paths, &work.id, "info", "job_canceled", json!({}));
        }
        result
    }

    fn run_desktop_job_type(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &impl Fn() -> bool,
    ) -> Result<DesktopJobTypePublication> {
        let artifacts_dir = job_artifacts_dir(paths, &work.id)?;
        check_canceled(canceled)?;
        jobs::log_line(paths, &work.id, "info", "job_started",
            json!({"type": work.kind, "incident_id": Value::Null, "span_id": Value::Null}))?;
        let canceled_dyn: &dyn Fn() -> bool = canceled;
        let publication = match work.kind.as_str() {
            DUMMY_JOB_KIND => self.run_dummy(work, canceled)?,
            CLEAN_VOCALS_JOB_KIND => self.run_clean_vocals(work, paths, canceled_dyn)?,
            TTS_PREVIEW_JOB_KIND | TTS_NEURAL_JOB_KIND => self.run_tts_preview(work, paths, &artifacts_dir, canceled_dyn)?,
            EXPERIMENTAL_RENDER_JOB_KIND => self.run_experimental_render(work, paths, canceled_dyn)?,
            INSTALL_PHASE2_JOB_KIND => self.run_install_phase2(work, paths, canceled_dyn)?,
            _ => return Err(EngineError::InstallFailed(format!("unknown job type in db: {}", work.kind))),
        };
        check_canceled(canceled)?;
        Ok(publication)
    }

    pub(crate) fn finish_desktop_job_type(
        &self, work: &TrialWork, paths: &AppPaths, publication: &DesktopJobTypePublication,
    ) -> std::result::Result<(), String> {
        let mut vars = attempt_binding(work);
        vars["kind"] = json!(work.kind);
        vars["now"] = json!(now_ms());
        // WP-0372 (VV-0372-TD-011): the artifact's text travels guarded; `$vv_artifact` strips it.
        vars["artifact"] = json!(publication.artifact);
        crate::surreal_store_text::guard_artifact(&mut vars["artifact"]);
        let rows = {
            let _writer = self.lock_trial_work()?;
            self.query(&crate::surreal_store_text::with_text(PUBLISH), vars)?
        };
        if rows.last().and_then(Value::as_array).is_some_and(|rows| !rows.is_empty()) {
            let _ = jobs::log_line(paths, &work.id, "info", "job_succeeded", json!({}));
        }
        Ok(())
    }

    fn run_dummy(&self, work: &TrialWork, canceled: &impl Fn() -> bool) -> Result<DesktopJobTypePublication> {
        let params: DummySleepParams = serde_json::from_value(work.params.clone())?;
        let total = params.seconds.max(1);
        for index in 0..total {
            check_canceled(canceled)?;
            std::thread::sleep(Duration::from_secs(1));
            self.desktop_localization_job_progress(work, ((index + 1) as f32) / (total as f32))?;
        }
        Ok(DesktopJobTypePublication::plain())
    }

    fn run_clean_vocals(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &dyn Fn() -> bool,
    ) -> Result<DesktopJobTypePublication> {
        self.desktop_localization_job_progress(work, 0.05)?;
        let params: CleanVocalsParams = serde_json::from_value(work.params.clone())?;
        check_canceled(&canceled)?;
        jobs::log_line(paths, &work.id, "info", "clean_vocals_begin", json!({"item_id": &params.item_id}))?;
        let item = self.job_types_item(&params.item_id).map_err(EngineError::InstallFailed)?;
        let vocals = self.job_types_vocals_stem(paths, &item.id)?.ok_or_else(|| EngineError::InstallFailed(
            "vocals stem not found; run Separate first (Spleeter or Demucs)".to_string(),
        ))?;
        let out_dir = localization_owned_directory(paths, &["derived", "items", &item.id, "cleanup"])
            .map_err(EngineError::InstallFailed)?;
        let out_path = out_dir.join("vocals_clean_v1.wav");
        if fs::metadata(&out_path).map(|meta| meta.len()).unwrap_or(0) > 0 {
            self.desktop_localization_job_progress(work, 1.0)?;
            jobs::log_line(paths, &work.id, "info", "clean_vocals_resume_skip_existing", json!({"out_path": &out_path}))?;
            return Ok(DesktopJobTypePublication::plain());
        }
        // Rendered beside the output and renamed into place, so a canceled or failed attempt
        // never leaves a partial file that a later run would accept as finished.
        let staging = out_dir.join(format!("vocals_clean_v1.{}.partial.wav", work.id));
        let filter = "highpass=f=80,lowpass=f=12000,afftdn=nf=-25";
        let mut command = cmd::command(paths.ffmpeg_cmd());
        command.args(["-nostdin", "-y"]).arg("-i").arg(&vocals).args(["-af", filter])
            .args(["-c:a", "pcm_s16le", "-ar", "44100", "-ac", "2"]).arg(&staging);
        let output = run_command(paths, &mut command, jobs::FFMPEG_FILTER_TIMEOUT_SECS, canceled);
        let output = match output {
            Ok(output) => output,
            Err(error) => {
                let _ = fs::remove_file(&staging);
                return Err(match error {
                    CommandRunError::Spawn(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        EngineError::ExternalToolMissing { tool: "ffmpeg".to_string() }
                    }
                    CommandRunError::Spawn(error) | CommandRunError::Wait(error) => EngineError::Io(error),
                    CommandRunError::Canceled => EngineError::JobInterruptedByShutdown,
                    CommandRunError::TimedOut(limit) => EngineError::ExternalToolFailed {
                        tool: "ffmpeg".to_string(), code: None,
                        stderr: format!("vocal cleanup timed out after {limit}s"),
                    },
                });
            }
        };
        if !output.status.success() {
            let _ = fs::remove_file(&staging);
            return Err(EngineError::ExternalToolFailed {
                tool: "ffmpeg".to_string(), code: output.status.code(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        if let Err(error) = check_canceled(&canceled) {
            let _ = fs::remove_file(&staging);
            return Err(error);
        }
        fs::rename(&staging, &out_path)?;
        self.desktop_localization_job_progress(work, 0.95)?;
        jobs::log_line(paths, &work.id, "info", "clean_vocals_done", json!({"out_path": &out_path, "filter": filter}))?;
        Ok(DesktopJobTypePublication::plain())
    }

    /// SQLite `separation_vocals_path_best_effort` prefers Demucs over Spleeter. SurrealDB
    /// separations publish their stems as job artifacts; migrated items keep the SQLite files.
    fn job_types_vocals_stem(&self, paths: &AppPaths, item_id: &str) -> Result<Option<PathBuf>> {
        for backend in ["demucs", "spleeter"] {
            let mut vars = identifier_binding(item_id);
            vars["backend"] = json!(backend);
            let mut rows: Vec<DesktopDubArtifact> = self.localization_query(SEPARATION_ARTIFACT, vars)
                .map_err(EngineError::InstallFailed)?;
            let Some(artifact) = rows.pop() else { continue };
            if let Some(file) = artifact.files.iter().find(|file| file.kind == "vocals_stem") {
                verify_file_identity(paths, file)?;
                return Ok(Some(PathBuf::from(&file.path)));
            }
        }
        let item_dir = paths.derived_item_dir(item_id);
        for legacy in ["demucs_two_stems_v1", "spleeter_2stems"] {
            let path = item_dir.join("separation").join(legacy).join("vocals.wav");
            if path.exists() {
                return Ok(Some(localization_profile_file(paths, &path.to_string_lossy())
                    .map_err(EngineError::InstallFailed)?));
            }
        }
        Ok(None)
    }

    /// The subtitle track, document, item and speaker settings a TTS job renders, from the store.
    fn job_types_render_inputs(
        &self, paths: &AppPaths, item_id: &str, track_id: &str, mismatch: &str,
    ) -> Result<(SubtitleTrackRow, SubtitleDocument, crate::library::LibraryItem, HashMap<String, SpeakerRenderSettings>)> {
        let track = self.desktop_localization_track(track_id).map_err(EngineError::InstallFailed)?
            .ok_or_else(|| EngineError::InstallFailed(format!("subtitle track not found: {track_id}")))?;
        if track.item_id != item_id {
            return Err(EngineError::InstallFailed(format!(
                "{mismatch} item_id mismatch: params.item_id={item_id} track.item_id={}", track.item_id
            )));
        }
        let doc = self.desktop_localization_load_track(paths, track_id).map_err(EngineError::InstallFailed)?;
        let item = self.job_types_item(item_id).map_err(EngineError::InstallFailed)?;
        let settings = self.desktop_localization_speakers(&item.id).map_err(EngineError::InstallFailed)?;
        Ok((track, doc, item, render_settings(settings)))
    }

    fn run_tts_preview(
        &self, work: &TrialWork, paths: &AppPaths, artifacts_dir: &Path, canceled: &dyn Fn() -> bool,
    ) -> Result<DesktopJobTypePublication> {
        let neural = work.kind == TTS_NEURAL_JOB_KIND;
        self.desktop_localization_job_progress(work, 0.05)?;
        let params: TtsPreviewParams = serde_json::from_value(work.params.clone())?;
        check_canceled(&canceled)?;
        jobs::log_line(paths, &work.id, "info", "tts_preview_begin", json!({
            "item_id": &params.item_id, "source_track_id": &params.source_track_id,
            "backend": if neural { "neural_local_v1" } else { "pyttsx3_v1" },
        }))?;
        if neural {
            if !tools::tts_neural_local_v1_pack_status(paths).installed {
                return Err(EngineError::InstallFailed(
                    "Neural TTS local pack is not installed. Open Diagnostics -> Tools -> Install Neural TTS local pack.".to_string(),
                ));
            }
        } else if !tools::tts_preview_pack_status(paths).installed {
            return Err(EngineError::InstallFailed(
                "TTS preview pack is not installed. Open Diagnostics -> Tools -> Install TTS preview pack.".to_string(),
            ));
        }
        let (track, doc, item, settings) =
            self.job_types_render_inputs(paths, &params.item_id, &params.source_track_id, "tts preview job")?;
        let backend_dir = if neural { "tts_neural_local_v1" } else { "pyttsx3_v1" };
        let out_dir = localization_owned_directory(paths, &["derived", "items", &item.id, "tts_preview", backend_dir])
            .map_err(EngineError::InstallFailed)?;
        let segments_dir = out_dir.join("segments");
        fs::create_dir_all(&segments_dir)?;
        let manifest_path = out_dir.join("manifest.json");
        if manifest_path.exists() {
            self.desktop_localization_job_progress(work, 1.0)?;
            jobs::log_line(paths, &work.id, "info", "tts_preview_resume_skip_existing", json!({"manifest_path": &manifest_path}))?;
            return Ok(DesktopJobTypePublication::plain());
        }

        #[derive(Serialize)]
        struct RequestSegment {
            index: u32,
            speaker: Option<String>,
            voice_id: Option<String>,
            text: String,
            out_path: String,
        }
        let mut request = Vec::new();
        for segment in &doc.segments {
            let text = segment.text.trim();
            if text.is_empty() {
                continue;
            }
            let speaker = segment_speaker(segment.speaker.as_deref());
            let render = speaker.as_ref().and_then(|key| settings.get(key)).cloned().unwrap_or_default();
            request.push(RequestSegment {
                index: segment.index,
                speaker,
                voice_id: render.voice_id.clone(),
                text: jobs::prepare_tts_text(text, &render),
                out_path: segments_dir.join(format!("seg_{:04}.wav", segment.index)).to_string_lossy().to_string(),
            });
        }
        let request_path = artifacts_dir.join(if neural { "tts_request_neural_v1.json" } else { "tts_request.json" });
        fs::write(&request_path, format!("{}\n", serde_json::to_string_pretty(&request)?))?;
        check_canceled(&canceled)?;
        let python = tools::python_venv_python_path(paths).map_err(|_| EngineError::InstallFailed(
            "Python toolchain is not set up. Open Diagnostics -> Tools -> Setup Python toolchain.".to_string(),
        ))?;
        let script_path = artifacts_dir.join(if neural { "tts_neural_local_v1.py" } else { "tts_pyttsx3_v1.py" });
        fs::write(&script_path, if neural { TTS_NEURAL_SCRIPT } else { TTS_PYTTSX3_SCRIPT })?;
        let kokoro_args = if neural { jobs::kokoro_pinned_snapshot_args(paths)? } else { Vec::new() };
        jobs::log_line(paths, &work.id, "info",
            if neural { "tts_preview_neural_python_begin" } else { "tts_preview_python_begin" },
            json!({"request_path": &request_path, "segments": request.len()}))?;
        let mut command = cmd::command(&python);
        command.arg(&script_path).arg("--request").arg(&request_path);
        if neural {
            command.args(&kokoro_args);
        }
        command.env("PYTHONNOUSERSITE", "1")
            .env("XDG_CACHE_HOME", paths.cache_dir().join("python").to_string_lossy().to_string());
        if neural {
            command.env("HF_HOME", paths.huggingface_cache_dir().to_string_lossy().to_string())
                .env("HUGGINGFACE_HUB_CACHE", paths.huggingface_cache_dir().join("hub").to_string_lossy().to_string())
                .env("HF_HUB_OFFLINE", "1").env("TRANSFORMERS_OFFLINE", "1");
        }
        let label = if neural { "neural TTS script" } else { "pyttsx3 script" };
        let output = match run_command(paths, &mut command, jobs::PYTHON_MODEL_JOB_TIMEOUT_SECS, canceled) {
            Ok(output) => output,
            Err(CommandRunError::Spawn(error)) => {
                return Err(EngineError::InstallFailed(format!("failed to run {label}: {error}")));
            }
            Err(CommandRunError::Wait(error)) => {
                return Err(EngineError::InstallFailed(format!("{label} failed while running: {error}")));
            }
            Err(CommandRunError::Canceled) => return Err(EngineError::JobInterruptedByShutdown),
            Err(CommandRunError::TimedOut(limit)) => {
                return Err(EngineError::InstallFailed(format!("{label} timed out after {limit}s")));
            }
        };
        if !output.status.success() {
            return Err(EngineError::InstallFailed(format!(
                "{label} failed (code={:?}): {}", output.status.code(), String::from_utf8_lossy(&output.stderr).trim(),
            )));
        }
        self.desktop_localization_job_progress(work, 0.80)?;

        #[derive(Serialize)]
        struct ManifestSegment {
            index: u32,
            start_ms: i64,
            end_ms: i64,
            speaker: Option<String>,
            tts_voice_id: Option<String>,
            text: String,
            audio_path: Option<String>,
            audio_exists: bool,
        }
        #[derive(Serialize)]
        struct Manifest {
            schema_version: u32,
            backend: String,
            item_id: String,
            track_id: String,
            segments: Vec<ManifestSegment>,
        }
        let segments = doc.segments.iter().map(|segment| {
            let audio_path = segments_dir.join(format!("seg_{:04}.wav", segment.index));
            let exists = audio_path.exists();
            let speaker = segment_speaker(segment.speaker.as_deref());
            let render = speaker.as_ref().and_then(|key| settings.get(key)).cloned().unwrap_or_default();
            ManifestSegment {
                index: segment.index, start_ms: segment.start_ms, end_ms: segment.end_ms, speaker,
                tts_voice_id: render.voice_id.clone(), text: jobs::prepare_tts_text(&segment.text, &render),
                audio_path: exists.then(|| audio_path.to_string_lossy().to_string()), audio_exists: exists,
            }
        }).collect();
        let manifest = Manifest {
            schema_version: 1,
            backend: if neural { "neural_local_v1" } else { "pyttsx3_v1" }.to_string(),
            item_id: item.id.clone(),
            track_id: track.id.clone(),
            segments,
        };
        fs::write(&manifest_path, format!("{}\n", serde_json::to_string_pretty(&manifest)?))?;
        self.desktop_localization_job_progress(work, 0.95)?;
        jobs::log_line(paths, &work.id, "info", "tts_preview_done",
            json!({"manifest_path": &manifest_path, "segments_dir": &segments_dir}))?;
        Ok(DesktopJobTypePublication::plain())
    }

    fn run_experimental_render(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &dyn Fn() -> bool,
    ) -> Result<DesktopJobTypePublication> {
        #[derive(Serialize)]
        struct RequestSegment {
            index: u32,
            start_ms: i64,
            end_ms: i64,
            speaker: Option<String>,
            text: String,
            out_path: String,
            tts_voice_id: Option<String>,
            tts_voice_profile_path: Option<String>,
            tts_voice_profile_paths: Vec<String>,
            style_preset: Option<String>,
            prosody_preset: Option<String>,
            pronunciation_overrides: Option<String>,
            render_mode: Option<String>,
            subtitle_prosody_mode: Option<String>,
        }
        #[derive(Serialize)]
        struct Request {
            schema_version: u32,
            backend_id: String,
            item_id: String,
            track_id: String,
            variant_label: Option<String>,
            manifest_path: String,
            report_path: String,
            output_dir: String,
            segments: Vec<RequestSegment>,
        }

        self.desktop_localization_job_progress(work, 0.05)?;
        let params: ExperimentalRenderParams = serde_json::from_value(work.params.clone())?;
        let pipeline = params.pipeline.clone().unwrap_or_default();
        let backend_id = params.backend_id.trim().to_ascii_lowercase();
        let variant_label = jobs::normalize_variant_label(
            params.variant_label.as_deref().or(pipeline.variant_label.as_deref()),
        );
        if backend_id.is_empty() {
            return Err(EngineError::InstallFailed("experimental backend_id is empty".to_string()));
        }
        check_canceled(&canceled)?;
        jobs::log_line(paths, &work.id, "info", "experimental_backend_render_begin", json!({
            "item_id": &params.item_id, "source_track_id": &params.source_track_id,
            "backend_id": &backend_id, "variant_label": variant_label.clone(),
        }))?;
        let (track, doc, item, mut settings) =
            self.job_types_render_inputs(paths, &params.item_id, &params.source_track_id, "experimental render")?;
        safe_item_directory_name(&item.id)?;
        let item_dir = localization_owned_directory(paths, &["derived", "items", &item.id])
            .map_err(EngineError::InstallFailed)?;
        let out_dir = jobs::tts_variant_dir(&item_dir, &jobs::tts_backend_dir_name(&backend_id), variant_label.as_deref());
        reject_reparse_below(paths, &out_dir)?;
        let segments_dir = out_dir.join("segments");
        fs::create_dir_all(&segments_dir)?;
        reject_reparse_below(paths, &segments_dir)?;
        let request_path = out_dir.join("request.json");
        let manifest_path = out_dir.join("manifest.json");
        let report_path = out_dir.join("report.json");
        if manifest_path.exists() {
            self.desktop_localization_job_progress(work, 1.0)?;
            jobs::log_line(paths, &work.id, "info", "experimental_backend_render_resume_skip_existing", json!({
                "backend_id": &backend_id, "manifest_path": &manifest_path, "variant_label": variant_label.clone(),
            }))?;
            return self.experimental_publication(work, paths, &backend_id, variant_label.as_deref(),
                &track.id, &manifest_path, &report_path);
        }
        jobs::apply_speaker_overrides(&mut settings, &pipeline.speaker_overrides);
        let request = Request {
            schema_version: 1,
            backend_id: backend_id.clone(),
            item_id: item.id.clone(),
            track_id: track.id.clone(),
            variant_label: variant_label.clone(),
            manifest_path: manifest_path.to_string_lossy().to_string(),
            report_path: report_path.to_string_lossy().to_string(),
            output_dir: out_dir.to_string_lossy().to_string(),
            segments: doc.segments.iter().map(|segment| {
                let speaker = segment_speaker(segment.speaker.as_deref());
                let render = speaker.as_ref().and_then(|key| settings.get(key)).cloned().unwrap_or_default();
                RequestSegment {
                    index: segment.index, start_ms: segment.start_ms, end_ms: segment.end_ms, speaker,
                    text: jobs::prepare_tts_text(&segment.text, &render),
                    out_path: segments_dir.join(format!("seg_{:04}.wav", segment.index)).to_string_lossy().to_string(),
                    tts_voice_id: render.voice_id.clone(),
                    tts_voice_profile_path: render.primary_profile_path.clone(),
                    tts_voice_profile_paths: render.profile_paths.clone(),
                    style_preset: render.style_preset.clone(),
                    prosody_preset: render.prosody_preset.clone(),
                    pronunciation_overrides: render.pronunciation_overrides.clone(),
                    render_mode: render.render_mode.clone(),
                    subtitle_prosody_mode: render.subtitle_prosody_mode.clone(),
                }
            }).collect(),
        };
        fs::write(&request_path, format!("{}\n", serde_json::to_string_pretty(&request)?))?;
        self.desktop_localization_job_progress(work, 0.12)?;
        let resolved = crate::voice_backend_adapters::resolve_voice_backend_adapter_render_command(
            paths, &backend_id, &request_path, &manifest_path, &report_path, &out_dir, &item.id, &track.id,
            variant_label.as_deref(),
        )?;
        jobs::log_line(paths, &work.id, "info", "experimental_backend_render_command", json!({
            "backend_id": &backend_id, "program": &resolved.program, "args": &resolved.args,
            "current_dir": &resolved.current_dir, "request_path": &request_path,
            "manifest_path": &manifest_path, "report_path": &report_path,
        }))?;
        let mut command = cmd::command(&resolved.program);
        if let Some(current_dir) = resolved.current_dir.as_deref() {
            command.current_dir(current_dir);
        }
        command.args(&resolved.args);
        let output = match run_command(paths, &mut command, jobs::EXPERIMENTAL_VOICE_BACKEND_TIMEOUT_SECS, canceled) {
            Ok(output) => output,
            Err(CommandRunError::Spawn(error)) => {
                return Err(EngineError::InstallFailed(format!("experimental backend {backend_id} could not start: {error}")));
            }
            Err(CommandRunError::Wait(error)) => {
                return Err(EngineError::InstallFailed(format!("experimental backend {backend_id} failed while running: {error}")));
            }
            Err(CommandRunError::Canceled) => {
                // SQLite reports this cancellation as a failure of the attempt; the job row is
                // already canceled, so the worker only skips publication.
                check_canceled(&canceled)?;
                return Err(EngineError::InstallFailed("job canceled while running experimental backend".to_string()));
            }
            Err(CommandRunError::TimedOut(limit)) => {
                return Err(EngineError::InstallFailed(format!("experimental backend {backend_id} timed out after {limit}s")));
            }
        };
        self.desktop_localization_job_progress(work, 0.72)?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !report_path.exists() {
            let report = json!({
                "schema_version": 1, "generated_at_ms": now_ms(), "backend_id": &backend_id,
                "item_id": &item.id, "track_id": &track.id, "variant_label": variant_label.clone(),
                "request_path": request_path.to_string_lossy().to_string(),
                "manifest_path": manifest_path.to_string_lossy().to_string(),
                "exit_code": output.status.code(), "stdout": &stdout, "stderr": &stderr,
            });
            fs::write(&report_path, format!("{}\n", serde_json::to_string_pretty(&report)?))?;
        }
        if !output.status.success() {
            let detail = if !stderr.is_empty() { stderr } else if !stdout.is_empty() { stdout } else {
                "no stderr/stdout captured".to_string()
            };
            return Err(EngineError::InstallFailed(format!(
                "experimental backend {backend_id} failed (code={:?}): {detail}", output.status.code(),
            )));
        }
        if !manifest_path.exists() {
            return Err(EngineError::InstallFailed(format!(
                "experimental backend {backend_id} completed without writing manifest.json"
            )));
        }
        let publication = self.experimental_publication(work, paths, &backend_id, variant_label.as_deref(),
            &track.id, &manifest_path, &report_path)?;
        self.desktop_localization_job_progress(work, 0.95)?;
        let rendered = publication.artifact.as_ref()
            .map_or(0, |artifact| artifact.files.iter().filter(|file| file.kind == "voice_segment").count());
        jobs::log_line(paths, &work.id, "info", "experimental_backend_render_done", json!({
            "backend_id": &backend_id, "manifest_path": &manifest_path, "report_path": &report_path,
            "rendered_segments": rendered, "variant_label": variant_label,
        }))?;
        Ok(publication)
    }

    /// Validates the backend's manifest like the SQLite runner and records it as the job's
    /// `render` artifact, the input the native mix stage reads for this backend and variant.
    #[allow(clippy::too_many_arguments)]
    fn experimental_publication(
        &self, work: &TrialWork, paths: &AppPaths, backend_id: &str, variant_label: Option<&str>,
        track_id: &str, manifest_path: &Path, report_path: &Path,
    ) -> Result<DesktopJobTypePublication> {
        #[derive(Deserialize)]
        struct ManifestSegment {
            #[serde(default)]
            audio_path: Option<String>,
            #[serde(default)]
            audio_exists: bool,
        }
        #[derive(Deserialize)]
        struct Manifest {
            #[serde(default)]
            track_id: Option<String>,
            #[serde(default)]
            segments: Vec<ManifestSegment>,
        }
        let manifest: Manifest = serde_json::from_slice(&fs::read(manifest_path)?)?;
        let manifest_track = manifest.track_id.as_deref().map(str::trim).filter(|value| !value.is_empty());
        if manifest_track != Some(track_id) {
            return Err(EngineError::InstallFailed(format!(
                "experimental backend manifest track_id mismatch: expected {track_id} got {}",
                manifest_track.unwrap_or("(missing)")
            )));
        }
        let mut files = Vec::new();
        for segment in &manifest.segments {
            let Some(audio) = segment.audio_path.as_deref().filter(|path| segment.audio_exists && Path::new(path).exists()) else {
                continue;
            };
            files.push(file_identity("voice_segment", &localization_profile_file(paths, audio)
                .map_err(EngineError::InstallFailed)?)?);
        }
        if files.is_empty() {
            return Err(EngineError::InstallFailed(format!(
                "experimental backend {backend_id} produced no usable rendered segments"
            )));
        }
        if let Ok(report) = localization_profile_file(paths, &report_path.to_string_lossy()) {
            if let Ok(identity) = file_identity("voice_report", &report) {
                files.push(identity);
            }
        }
        let manifest = file_identity("render", &localization_profile_file(paths, &manifest_path.to_string_lossy())
            .map_err(EngineError::InstallFailed)?)?;
        Ok(DesktopJobTypePublication {
            artifact: Some(DesktopDubArtifact {
                kind: "render".into(),
                job_id: work.id.clone(),
                attempt_no: work.attempt,
                variant_key: dub_media::dub_variant_key(variant_label),
                source_track_id: Some(track_id.to_owned()),
                backend: Some(jobs::canonical_tts_backend_id(backend_id)),
                path: manifest.path,
                bytes: manifest.bytes,
                sha256: manifest.sha256,
                files,
                voice_clone_outcome: None,
                used_source_audio_fallback: false,
            }),
        })
    }
}

pub(super) fn job_artifacts_dir(paths: &AppPaths, job_id: &str) -> Result<PathBuf> {
    safe_item_directory_name(job_id)?;
    localization_owned_directory(paths, &["derived", "jobs", job_id]).map_err(EngineError::InstallFailed)
}

fn segment_speaker(speaker: Option<&str>) -> Option<String> {
    speaker.map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

/// SQLite `speaker_render_settings_by_key`, from the store's speaker rows.
fn render_settings(settings: Vec<ItemSpeakerSetting>) -> HashMap<String, SpeakerRenderSettings> {
    settings.into_iter().map(|setting| (setting.speaker_key, SpeakerRenderSettings {
        voice_id: setting.tts_voice_id,
        primary_profile_path: setting.tts_voice_profile_path,
        profile_paths: setting.tts_voice_profile_paths,
        style_preset: setting.style_preset,
        prosody_preset: setting.prosody_preset,
        pronunciation_overrides: setting.pronunciation_overrides,
        render_mode: setting.render_mode,
        subtitle_prosody_mode: setting.subtitle_prosody_mode,
    })).collect()
}

/// Creates nothing; refuses an existing directory reached through a link below the item folder.
fn reject_reparse_below(paths: &AppPaths, directory: &Path) -> Result<()> {
    let root = crate::surreal_desktop_localization::profile_root(paths).map_err(EngineError::InstallFailed)?;
    let relative = crate::surreal_desktop_localization::strip_profile_prefix(directory, &root)
        .ok_or_else(|| EngineError::InstallFailed("Localization output is outside the profile".into()))?;
    let mut current = root;
    for part in relative.components() {
        current.push(part);
        if current.exists() {
            crate::surreal_desktop_localization::reject_reparse(&current).map_err(EngineError::InstallFailed)?;
        }
    }
    Ok(())
}

fn file_identity(kind: &str, path: &Path) -> Result<DesktopDubArtifactFile> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let bytes = std::io::copy(&mut file, &mut hasher)?;
    if bytes == 0 {
        return Err(EngineError::InstallFailed("A rendered voice artifact is empty".into()));
    }
    Ok(DesktopDubArtifactFile {
        kind: kind.into(), path: path.to_string_lossy().into_owned(), bytes, sha256: hex::encode(hasher.finalize()),
    })
}

fn verify_file_identity(paths: &AppPaths, expected: &DesktopDubArtifactFile) -> Result<()> {
    let path = localization_profile_file(paths, &expected.path).map_err(EngineError::InstallFailed)?;
    let actual = file_identity(&expected.kind, &path)?;
    if actual.bytes != expected.bytes || actual.sha256 != expected.sha256 {
        return Err(EngineError::InstallFailed("A committed separation stem no longer matches its recorded bytes".into()));
    }
    Ok(())
}
