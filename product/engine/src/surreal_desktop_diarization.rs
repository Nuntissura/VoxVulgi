use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use uuid::Uuid;

use crate::jobs::{
    assign_diarization_speakers, normalize_diarization_speaker_count, DiarizationSpeakerCountRequest,
    DiarizeLocalV1Output, DiarizeLocalV1Params, JobRow, NormalizedDiarizationSpeakerCount,
};
use crate::paths::AppPaths;
use crate::subtitle_tracks::{self, SubtitleTrackRow};
use crate::surreal_desktop_asr::{attempt_binding, check_canceled, safe_item_directory_name};
use crate::surreal_desktop_localization::{
    identifier_binding, localization_media_input, localization_owned_directory, localization_profile_file,
    localization_runtime_file,
    localization_record_key, write_subtitle_artifacts,
};
use crate::surreal_desktop_localization_run::{enqueue_localization_stage, LocalizationStageContext};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::{cmd, ffmpeg, models, persistence, subtitles, EngineError, Result};

pub(crate) const DIARIZATION_JOB_KIND: &str = "diarize_local_v1";
const BASELINE: &str = "resemblyzer_partials_cluster_v1";
const SCRIPT: &str = include_str!("../resources/diarize_local_v1.py");
const MODEL_SHA256: &str = "39373b86598fa3da9fcddee6142382efe09777e8d37dc9c0561f41f0070f134e";

const ENQUEUE: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = SELECT title FROM ONLY type::record('library_item', $item_id)
    WHERE media_path=string::slice($media_path, 1) AND (file_status ?? 'available')='available';
LET $source = SELECT VALUE vv_id FROM ONLY type::record('subtitle_track', $source_key)
    WHERE item_id=$item_id AND path=string::slice($source_path, 1);
IF $item = NONE OR $item = NULL OR $source = NONE OR $source = NULL {
    THROW 'Speaker detection source changed before queue admission';
};
CREATE type::record('job', $id) CONTENT {
    vv_id:$id, item_id:$item_id, type:'diarize_local_v1', track:'localization', lane:'single',
    status:'queued', progress:0.0, attempt_no:1, created_at_ms:$now, app_busy_attempts:0,
    params_json:string::slice($params, 1), target_title:$item.title,
    logs_path:string::slice($logs_path, 1), batch_id:$native_localization_batch
} RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
COMMIT TRANSACTION;
"#;

const PUBLISH: &str = r#"
BEGIN TRANSACTION;
LET $job = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
IF $job.status='running' AND $job.type='diarize_local_v1' AND $job.attempt_no=$attempt
    AND $job.trial_claim_nonce=$claim_nonce AND $ticket.attempt_no=$attempt {
    LET $item_id = $job.item_id;
    LET $kind = string::slice($kind, 1);
    LET $lang = string::slice($lang, 1);
    LET $format = string::slice($format, 1);
    LET $item = SELECT VALUE vv_id FROM ONLY type::record('library_item', $item_id)
        WHERE media_path=string::slice($media_path, 1) AND (file_status ?? 'available')='available';
    LET $source = SELECT VALUE vv_id FROM ONLY type::record('subtitle_track', $source_key)
        WHERE item_id=$item_id AND path=string::slice($source_path, 1)
            AND kind=$kind AND lang=$lang AND format=$format;
    IF $item = NONE OR $item = NULL OR $source = NONE OR $source = NULL {
        UPDATE $job SET status='failed', error='Speaker detection source changed before publication',
            finished_at_ms=$now, trial_claim_nonce=NULL RETURN NONE;
    } ELSE {
        LET $versions = SELECT VALUE version FROM subtitle_track WHERE item_id=$item_id
            AND kind=$kind AND lang=$lang AND format=$format ORDER BY version DESC LIMIT 1;
        CREATE type::record('subtitle_track', $track_key) CONTENT {
            vv_id:$track_id, item_id:$item_id, kind:$kind, lang:$lang, format:$format,
            path:string::slice($path, 1), created_by:'diarize:resemblyzer_partials_cluster_v1',
            version:($versions[0] ?? 0) + 1
        } RETURN NONE;
        UPDATE $job SET status='succeeded', progress=1.0, error=NULL, finished_at_ms=$now,
            native_localization_track_id=$track_id,
            trial_claim_nonce=NULL RETURN NONE;
    };
};
COMMIT TRANSACTION;
"#;

pub(crate) struct DesktopDiarizationPublication {
    track_id: String,
    path: PathBuf,
    media_path: String,
    source_track: SubtitleTrackRow,
}

impl SurrealTrial {
    pub fn desktop_enqueue_diarization(
        &self,
        paths: &AppPaths,
        item_id: String,
        source_track_id: String,
        backend: Option<String>,
        speaker_count: Option<DiarizationSpeakerCountRequest>,
    ) -> std::result::Result<JobRow, String> {
        self.desktop_enqueue_diarization_stage(paths, item_id, source_track_id, backend, speaker_count, None)
    }

    pub(crate) fn desktop_enqueue_diarization_stage(
        &self, paths: &AppPaths, item_id: String, source_track_id: String,
        backend: Option<String>, speaker_count: Option<DiarizationSpeakerCountRequest>,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        validate_backend(backend.as_deref()).map_err(|error| error.to_string())?;
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        let media_path = self.desktop_localization_media_path(item_id)?;
        localization_media_input(paths, &media_path)?;
        let source_track = self.desktop_diarization_track(item_id, source_track_id.trim())?;
        localization_profile_file(paths, &source_track.path)?;
        let speaker_count = speaker_count.unwrap_or_default();
        normalize_diarization_speaker_count(&speaker_count).map_err(|error| error.to_string())?;
        let params = DiarizeLocalV1Params::standalone(item_id.to_owned(), source_track.id.clone(), speaker_count);
        let params = serde_json::to_string(&params).map_err(|error| error.to_string())?;
        let id = Uuid::new_v4().to_string();
        let mut binding = identifier_binding(item_id);
        binding["id"] = json!(&id);
        binding["now"] = json!(now_ms());
        binding["params"] = json!(format!("~{params}"));
        binding["logs_path"] = json!(format!("~logs/jobs/{id}.jsonl"));
        binding["media_path"] = json!(format!("~{media_path}"));
        binding["source_key"] = json!(localization_record_key(&[&source_track.id])?);
        binding["source_path"] = json!(format!("~{}", source_track.path));
        enqueue_localization_stage(self, ENQUEUE, binding, &id, item_id, "diarize", context)?;
        let jobs = self.desktop_jobs_by_exact_ids(std::iter::once(id.as_str()))?;
        let [job]: [JobRow; 1] = jobs.try_into()
            .map_err(|_| "Speaker detection job could not be read back after enqueue")?;
        Ok(job)
    }

    pub(crate) fn prepare_desktop_diarization(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &impl Fn() -> bool,
    ) -> Result<DesktopDiarizationPublication> {
        let params: DiarizeLocalV1Params = serde_json::from_value(work.params.clone())?;
        if work.kind != DIARIZATION_JOB_KIND || !params.is_standalone() {
            return Err(EngineError::InstallFailed("This speaker detection job requires a localization continuation".into()));
        }
        validate_backend(params.backend.as_deref())?;
        let speaker_count = normalize_diarization_speaker_count(&params.speaker_count)?;
        check_canceled(canceled)?;
        let item_id = safe_item_directory_name(&params.item_id)?;
        let media_path = self.desktop_localization_media_path(item_id).map_err(EngineError::InstallFailed)?;
        let input = localization_media_input(paths, &media_path).map_err(EngineError::InstallFailed)?;
        let source_track = self.desktop_diarization_track(item_id, &params.source_track_id)
            .map_err(EngineError::InstallFailed)?;
        let source_path = localization_profile_file(paths, &source_track.path).map_err(EngineError::InstallFailed)?;
        let source = subtitle_tracks::load_document_from_path(&source_path)?;
        if subtitles::usable_segment_count(&source) == 0 {
            return Err(EngineError::InstallFailed("Speaker detection needs a subtitle track with usable cues".into()));
        }
        let ffmpeg_path = localization_runtime_file(paths, &paths.ffmpeg_bin_path().to_string_lossy())
            .map_err(|error| EngineError::InstallFailed(format!("Bundled FFmpeg is unavailable: {error}")))?;
        let python = verified_baseline_python(paths)?;
        check_canceled(canceled)?;

        let track_id = Uuid::new_v4().to_string();
        let parent = localization_owned_directory(paths, &["derived", "items", item_id, "diarize"])
            .map_err(EngineError::InstallFailed)?;
        let directory = parent.join(&track_id);
        fs::create_dir(&directory)?;
        let audio = directory.join("audio_16k.wav");
        let diarization = (|| {
            ffmpeg::extract_isolated_audio_wav_16k_mono(&ffmpeg_path, &input, &audio, canceled)?;
            check_canceled(canceled)?;
            self.desktop_localization_job_progress(work, 0.25)?;
            run_baseline(&python, &directory, &audio, &speaker_count, canceled)
        })();
        let _ = fs::remove_file(&audio);
        check_canceled(canceled)?;
        let diarization = diarization?;
        if diarization.schema_version != Some(1) || diarization.algorithm.as_deref() != Some(BASELINE) {
            return Err(EngineError::InstallFailed("Speaker detection returned an unexpected output format".into()));
        }
        let labeled = assign_diarization_speakers(&source, &diarization.segments);
        let labeled_count = labeled.segments.iter().filter(|segment| {
            !segment.text.trim().is_empty() && segment.speaker.as_deref().is_some_and(|speaker| !speaker.trim().is_empty())
        }).count();
        if labeled_count == 0 {
            return Err(EngineError::InstallFailed("Speaker detection found no speech turns overlapping usable subtitle cues".into()));
        }
        self.desktop_localization_job_progress(work, 0.85)?;
        let artifacts = ["json", "srt", "vtt"].map(|extension| directory.join(format!("source.speakers.{extension}")));
        write_subtitle_artifacts(&artifacts, subtitles::render_artifacts(&labeled)?)
            .map_err(EngineError::InstallFailed)?;
        let report = json!({
            "schema_version":1, "job_id":work.id, "item_id":item_id,
            "source_track_id":source_track.id, "output_track_id":track_id,
            "backend":BASELINE, "algorithm":BASELINE,
            "speaker_count":speaker_count, "script_speaker_count":diarization.speaker_count,
            "observed_speakers":diarization.observed_speakers, "raw_turn_count":diarization.segments.len(),
            "subtitle_segment_count":labeled.segments.len(), "labeled_segment_count":labeled_count,
        });
        persistence::atomic_write_text(
            &directory.join("diarization_report.json"),
            &format!("{}\n", serde_json::to_string_pretty(&report)?),
        )?;
        check_canceled(canceled)?;
        let [path, _, _] = artifacts;
        Ok(DesktopDiarizationPublication { track_id, path, media_path, source_track })
    }

    pub(crate) fn finish_desktop_diarization(
        &self, work: &TrialWork, publication: &DesktopDiarizationPublication,
    ) -> std::result::Result<(), String> {
        let source = &publication.source_track;
        let mut binding = attempt_binding(work);
        binding["now"] = json!(now_ms());
        binding["track_id"] = json!(&publication.track_id);
        binding["track_key"] = json!(localization_record_key(&[&publication.track_id])?);
        binding["path"] = json!(format!("~{}", publication.path.to_string_lossy()));
        binding["media_path"] = json!(format!("~{}", publication.media_path));
        binding["source_key"] = json!(localization_record_key(&[&source.id])?);
        binding["source_path"] = json!(format!("~{}", source.path));
        binding["kind"] = json!(format!("~{}", source.kind));
        binding["lang"] = json!(format!("~{}", source.lang));
        binding["format"] = json!(format!("~{}", source.format));
        let _writer = self.lock_trial_work()?;
        self.query(PUBLISH, binding)?;
        Ok(())
    }

    fn desktop_diarization_track(&self, item_id: &str, track_id: &str) -> std::result::Result<SubtitleTrackRow, String> {
        self.desktop_localization_track(track_id)?
            .filter(|track| track.item_id == item_id)
            .ok_or_else(|| "The selected subtitle track does not belong to this item".into())
    }
}

fn validate_backend(backend: Option<&str>) -> Result<()> {
    let backend = backend.unwrap_or("").trim();
    if backend.is_empty() || backend.eq_ignore_ascii_case("baseline") || backend.eq_ignore_ascii_case(BASELINE) {
        return Ok(());
    }
    Err(EngineError::InstallFailed("The isolated copy supports only the bundled baseline speaker detection backend".into()))
}

fn verified_baseline_python(paths: &AppPaths) -> Result<PathBuf> {
    let venv = paths.python_venv_dir();
    let owned_file = |path: &Path| {
        localization_runtime_file(paths, &path.to_string_lossy())
            .map_err(|error| EngineError::InstallFailed(format!("Bundled diarization runtime is unavailable: {error}")))
    };
    if paths.managed_offline() {
        // The managed runtime ships a self-contained interpreter: no venv config or Scripts folder.
        if !cfg!(windows) {
            return Err(EngineError::InstallFailed("The pinned offline diarization pack is available for Windows".into()));
        }
        let weights = owned_file(&venv.join("Lib/site-packages/resemblyzer/pretrained.pt"))?;
        models::verify_file(&weights, 17_090_379, MODEL_SHA256)?;
        return owned_file(&venv.join("python.exe"));
    }
    let config = fs::read_to_string(owned_file(&venv.join("pyvenv.cfg"))?)?;
    let home = config.lines().filter_map(|line| line.split_once('='))
        .find_map(|(key, value)| (key.trim() == "home").then(|| value.trim()))
        .filter(|home| !home.is_empty())
        .ok_or_else(|| EngineError::InstallFailed("Isolated diarization venv has no portable Python home".into()))?;
    let (executable, interpreter, weights) = if cfg!(windows) {
        ("python.exe", venv.join("Scripts/python.exe"), venv.join("Lib/site-packages/resemblyzer/pretrained.pt"))
    } else {
        return Err(EngineError::InstallFailed("The pinned offline diarization pack is available for Windows".into()));
    };
    owned_file(&Path::new(home).join(executable))?;
    let weights = owned_file(&weights)?;
    models::verify_file(&weights, 17_090_379, MODEL_SHA256)?;
    owned_file(&interpreter)
}

fn run_baseline(
    python: &Path, directory: &Path, audio: &Path, count: &NormalizedDiarizationSpeakerCount,
    canceled: &impl Fn() -> bool,
) -> Result<DiarizeLocalV1Output> {
    let script = directory.join("diarize_local_v1.py");
    let result = directory.join("diarization.json");
    fs::write(&script, SCRIPT)?;
    let mut command = cmd::command(python);
    command.args(["-I", "-B", "-u"]).arg(&script)
        .arg("--input").arg(audio).arg("--output").arg(&result)
        .arg("--speaker-count-mode").arg(&count.mode)
        .env("CUDA_VISIBLE_DEVICES", "-1")
        .current_dir(directory);
    for (option, value) in [
        ("--exact-speakers", count.exact_speakers),
        ("--min-speakers", count.min_speakers),
        ("--max-speakers", count.max_speakers),
    ] {
        if let Some(value) = value {
            command.arg(option).arg(value.to_string());
        }
    }
    for key in ["OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS", "NUMEXPR_NUM_THREADS", "NUMBA_NUM_THREADS"] {
        command.env(key, "4");
    }
    for (key, name) in [
        ("XDG_CACHE_HOME", "cache"), ("TORCH_HOME", "torch"), ("HF_HOME", "huggingface"),
        ("NUMBA_CACHE_DIR", "numba"), ("MPLCONFIGDIR", "matplotlib"),
    ] {
        command.env(key, directory.join(name));
    }
    let output = cmd::run_owned_output(&mut command, Duration::from_secs(3600), canceled);
    check_canceled(canceled)?;
    let output = output?;
    if !output.status.success() {
        return Err(EngineError::ExternalToolFailed {
            tool:"speaker detection".into(), code:output.status.code(),
            stderr:String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(serde_json::from_slice(&fs::read(result)?)?)
}
