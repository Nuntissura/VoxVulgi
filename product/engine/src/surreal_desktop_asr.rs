use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{empty_transcript_error_message, AsrLocalParams, JobRow};
use crate::models::ModelStore;
use crate::paths::AppPaths;
use crate::surreal_desktop_localization::{
    identifier_binding, localization_media_input, localization_owned_directory, localization_profile_file,
    localization_record_key, localization_runtime_file, write_subtitle_artifacts,
};
use crate::surreal_desktop_localization_run::{enqueue_localization_stage, LocalizationStageContext};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::{asr, ffmpeg, models, subtitles, EngineError, Result};

pub(crate) const ASR_JOB_KIND: &str = "asr_local";

const ITEM_SOURCE: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT media_path FROM ONLY type::record('library_item', $item_id)
    WHERE (file_status ?? 'available') = 'available';
"#;

const ENQUEUE_ASR: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $source_path = string::slice($media_path, 1);
LET $item = SELECT vv_id, title FROM ONLY type::record('library_item', $item_id)
    WHERE media_path = $source_path AND (file_status ?? 'available') = 'available';
IF $item = NONE OR $item = NULL { THROW 'ASR source changed before queue admission'; };
CREATE type::record('job', $id) CONTENT {
    vv_id:$id, item_id:$item_id, type:'asr_local', track:'localization', lane:'single',
    status:'queued', progress:0.0, attempt_no:1, created_at_ms:$now,
    app_busy_attempts:0, params_json:string::slice($params, 1), target_title:$item.title,
    logs_path:string::slice($logs_path, 1), batch_id:$native_localization_batch
} RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
COMMIT TRANSACTION;
"#;

const LOCALIZATION_JOB_PROGRESS: &str = r#"
LET $job = type::record('job', $id);
UPDATE $job SET progress=$progress WHERE status='running' AND type=$kind
    AND attempt_no=$attempt AND trial_claim_nonce=$claim_nonce RETURN VALUE vv_id;
"#;

const PUBLISH_ASR: &str = r#"
BEGIN TRANSACTION;
LET $job = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
IF $job.status = 'running' AND $job.type = 'asr_local' AND $job.attempt_no = $attempt
    AND $job.trial_claim_nonce = $claim_nonce AND $ticket.attempt_no = $attempt {
    LET $item_id = $job.item_id;
    LET $source_path = string::slice($media_path, 1);
    LET $item = SELECT VALUE vv_id FROM ONLY type::record('library_item', $item_id)
        WHERE media_path = $source_path AND (file_status ?? 'available') = 'available';
    IF $item = NONE OR $item = NULL {
        UPDATE $job SET status='failed', error='ASR source changed before publication',
            finished_at_ms=$now, trial_claim_nonce=NULL RETURN NONE;
    } ELSE {
        LET $lang = string::slice($lang, 1);
        LET $versions = SELECT VALUE version FROM subtitle_track WHERE item_id=$item_id
            AND kind='source' AND lang=$lang AND format='ytfetch_subtitle_json_v1'
            ORDER BY version DESC LIMIT 1;
        CREATE type::record('subtitle_track', $track_key) CONTENT {
            vv_id:$track_id, item_id:$item_id, kind:'source', lang:$lang, format:'ytfetch_subtitle_json_v1',
            path:string::slice($path, 1), created_by:string::slice($created_by, 1),
            version:($versions[0] ?? 0) + 1
        } RETURN NONE;
        UPDATE $job SET status='succeeded', progress=1.0, error=NULL, finished_at_ms=$now,
            native_localization_track_id=$track_id,
            trial_claim_nonce=NULL RETURN NONE;
    };
};
COMMIT TRANSACTION;
"#;

#[derive(Deserialize)]
struct SourceItem {
    media_path: String,
}

pub(crate) struct DesktopAsrPublication {
    track_id: String,
    path: PathBuf,
    media_path: String,
    lang: String,
    model_id: String,
}

impl SurrealTrial {
    pub fn desktop_enqueue_asr(
        &self,
        paths: &AppPaths,
        item_id: String,
        lang: Option<String>,
    ) -> std::result::Result<JobRow, String> {
        self.desktop_enqueue_asr_stage(paths, item_id, lang, None)
    }

    pub(crate) fn desktop_enqueue_asr_stage(
        &self, paths: &AppPaths, item_id: String, lang: Option<String>,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let item_id = item_id.trim();
        let media_path = self.desktop_localization_media_path(item_id)?;
        localization_media_input(paths, &media_path)?;
        let params = AsrLocalParams::standalone(item_id.to_owned(), lang, isolated_asr_model_id(paths)?);
        let params = serde_json::to_string(&params).map_err(|error| error.to_string())?;
        let id = Uuid::new_v4().to_string();
        let mut binding = identifier_binding(item_id);
        binding["id"] = json!(&id);
        binding["now"] = json!(now_ms());
        binding["params"] = json!(format!("~{params}"));
        binding["logs_path"] = json!(format!("~logs/jobs/{id}.jsonl"));
        binding["media_path"] = json!(format!("~{media_path}"));
        enqueue_localization_stage(self, ENQUEUE_ASR, binding, &id, item_id, "asr", context)?;
        let jobs = self.desktop_jobs_by_exact_ids(std::iter::once(id.as_str()))?;
        let [job]: [JobRow; 1] = jobs.try_into()
            .map_err(|_| "ASR job could not be read back after enqueue")?;
        Ok(job)
    }

    pub(crate) fn prepare_desktop_asr(
        &self,
        work: &TrialWork,
        paths: &AppPaths,
        canceled: &impl Fn() -> bool,
    ) -> Result<DesktopAsrPublication> {
        let params: AsrLocalParams = serde_json::from_value(work.params.clone())?;
        if work.kind != ASR_JOB_KIND || !params.is_standalone() {
            return Err(EngineError::InstallFailed("This ASR job requires a localization continuation".into()));
        }
        check_canceled(canceled)?;
        let media_path = self.desktop_localization_media_path(&params.item_id)
            .map_err(EngineError::InstallFailed)?;
        let input = localization_media_input(paths, &media_path)
            .map_err(EngineError::InstallFailed)?;
        let ffmpeg_path = localization_runtime_file(paths, &paths.ffmpeg_bin_path().to_string_lossy())
            .map_err(|error| EngineError::InstallFailed(format!("Bundled FFmpeg is unavailable: {error}")))?;
        let model = verified_asr_model(paths, &params.model_id)?;
        check_canceled(canceled)?;

        let track_id = Uuid::new_v4().to_string();
        let item_id = safe_item_directory_name(&params.item_id)?;
        let output_parent = localization_owned_directory(paths, &["derived", "items", item_id, "asr"])
            .map_err(EngineError::InstallFailed)?;
        let directory = output_parent.join(&track_id);
        fs::create_dir(&directory)?;
        let audio = directory.join("audio_16k.wav");
        let transcript = (|| {
            ffmpeg::extract_isolated_audio_wav_16k_mono(&ffmpeg_path, &input, &audio, canceled)?;
            check_canceled(canceled)?;
            self.desktop_localization_job_progress(work, 0.25)?;
            asr::transcribe_verified_whisper_wav_16k_mono(&model, &audio, params.lang.as_deref())
        })();
        let _ = fs::remove_file(&audio);
        check_canceled(canceled)?;
        let transcript = transcript?;
        if transcript.stats.usable_segment_count == 0 {
            return Err(EngineError::InstallFailed(empty_transcript_error_message(
                "ASR", transcript.stats.raw_segment_count, transcript.stats.usable_segment_count,
                &media_path,
            )));
        }
        self.desktop_localization_job_progress(work, 0.85)?;
        let artifacts = ["json", "srt", "vtt"].map(|ext| directory.join(format!("source.{ext}")));
        let contents = subtitles::render_artifacts(&transcript.doc)?;
        write_subtitle_artifacts(&artifacts, contents).map_err(EngineError::InstallFailed)?;
        check_canceled(canceled)?;
        let [path, _, _] = artifacts;
        Ok(DesktopAsrPublication {
            track_id, path, media_path, lang:transcript.doc.lang, model_id:params.model_id,
        })
    }

    pub(crate) fn finish_desktop_asr(
        &self,
        work: &TrialWork,
        publication: &DesktopAsrPublication,
    ) -> std::result::Result<(), String> {
        let _writer = self.lock_trial_work()?;
        let mut binding = attempt_binding(work);
        binding["now"] = json!(now_ms());
        binding["track_id"] = json!(&publication.track_id);
        binding["track_key"] = json!(localization_record_key(&[&publication.track_id])?);
        binding["path"] = json!(format!("~{}", publication.path.to_string_lossy()));
        binding["media_path"] = json!(format!("~{}", publication.media_path));
        binding["lang"] = json!(format!("~{}", publication.lang));
        binding["created_by"] = json!(format!("~asr:{}", publication.model_id));
        self.query(PUBLISH_ASR, binding)?;
        Ok(())
    }

    pub(crate) fn desktop_localization_media_path(&self, item_id: &str) -> std::result::Result<String, String> {
        let value = self.query(ITEM_SOURCE, identifier_binding(item_id))?
            .pop().ok_or("No ASR source response")?;
        let source: SourceItem = serde_json::from_value(value)
            .map_err(|_| "No available media for the requested localization item")?;
        Ok(source.media_path)
    }

    pub(crate) fn desktop_localization_job_progress(&self, work: &TrialWork, progress: f32) -> Result<()> {
        let _writer = self.lock_trial_work().map_err(EngineError::InstallFailed)?;
        let mut binding = attempt_binding(work);
        binding["progress"] = json!(progress);
        binding["kind"] = json!(work.kind);
        let rows = self.query(LOCALIZATION_JOB_PROGRESS, binding).map_err(EngineError::InstallFailed)?;
        if rows.last().and_then(Value::as_array).is_none_or(Vec::is_empty) {
            return Err(EngineError::JobInterruptedByShutdown);
        }
        Ok(())
    }
}

pub(crate) fn attempt_binding(work: &TrialWork) -> Value {
    json!({"id":work.id, "attempt":work.attempt, "claim_nonce":work.claim_nonce})
}

pub(crate) fn safe_item_directory_name(item_id: &str) -> Result<&str> {
    if item_id.is_empty() || !item_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) {
        return Err(EngineError::InstallFailed("Invalid ASR item ID for the derived directory".into()));
    }
    Ok(item_id)
}

pub(crate) fn check_canceled(canceled: &impl Fn() -> bool) -> Result<()> {
    if canceled() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    Ok(())
}

pub(crate) fn isolated_asr_model_id(paths: &AppPaths) -> std::result::Result<String, String> {
    let config = paths.asr_model_id_override_path();
    let model_id = match fs::symlink_metadata(&config) {
        Ok(_) => {
            localization_profile_file(paths, &config.to_string_lossy())?;
            paths.asr_model_id_override().map_err(|error| error.to_string())?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    Ok(model_id.unwrap_or_else(|| AppPaths::DEFAULT_ASR_MODEL_ID.to_owned()))
}

pub(crate) fn verified_asr_model(paths: &AppPaths, model_id: &str) -> Result<PathBuf> {
    let store = ModelStore::new(paths.clone());
    let model = store.model_spec_by_id(model_id)?;
    if model.task != "asr" {
        return Err(EngineError::InstallFailed(format!("{model_id} is not an ASR model")));
    }
    let model_root = paths.model_install_dir(&model.id, &model.version);
    let mut files = model.files.iter();
    let weights = files.next()
        .ok_or_else(|| EngineError::InstallFailed(format!("No manifest-pinned weights for {model_id}")))?;
    let verify = |file: &models::ModelFileSpec| {
        let path = model_root.join(&file.path);
        let path = localization_runtime_file(paths, &path.to_string_lossy()).map_err(|error| {
            EngineError::InstallFailed(format!("Bundled ASR model {model_id} is unavailable: {error}"))
        })?;
        models::verify_file(&path, file.size_bytes, &file.sha256)?;
        Ok::<_, EngineError>(path)
    };
    let model_path = verify(weights)?;
    for file in files {
        verify(file)?;
    }
    Ok(model_path)
}
