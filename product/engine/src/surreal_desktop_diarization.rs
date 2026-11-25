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
/// The optional backend the operator brings: their own Python with pyannote.audio, configured in
/// Diagnostics. It is never bundled and never installed by VoxVulgi.
const PYANNOTE: &str = "pyannote_byo_v1";
const PYANNOTE_DEFAULT_PIPELINE: &str = "pyannote/speaker-diarization-community-1";
/// The SQLite job runner's pyannote script, unchanged.
const PYANNOTE_SCRIPT: &str = r#"
import argparse
import json
import os

try:
    from pyannote.audio import Pipeline
except Exception as e:
    raise RuntimeError("pyannote.audio is required for pyannote_byo_v1") from e


def load_pipeline(pipeline_id, token):
    # API changed across versions; try both call signatures.
    try:
        return Pipeline.from_pretrained(pipeline_id, use_auth_token=token)
    except TypeError:
        return Pipeline.from_pretrained(pipeline_id, token=token)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--audio", required=True)
    ap.add_argument("--output", required=True)
    ap.add_argument("--pipeline", required=True)
    ap.add_argument("--speaker-count-mode", default="auto")
    ap.add_argument("--exact-speakers", type=int, default=0)
    ap.add_argument("--min-speakers", type=int, default=0)
    ap.add_argument("--max-speakers", type=int, default=0)
    args = ap.parse_args()

    token = os.environ.get("HF_TOKEN") or os.environ.get("HUGGINGFACE_HUB_TOKEN") or os.environ.get("PYANNOTE_TOKEN")
    pipeline = load_pipeline(args.pipeline, token)

    kwargs = {}
    mode = (args.speaker_count_mode or "auto").strip().lower()
    if mode == "exact" and args.exact_speakers > 0:
        kwargs["num_speakers"] = int(args.exact_speakers)
    elif mode == "range":
        if args.min_speakers > 0:
            kwargs["min_speakers"] = int(args.min_speakers)
        if args.max_speakers > 0:
            kwargs["max_speakers"] = int(args.max_speakers)

    result = pipeline(args.audio, **kwargs) if kwargs else pipeline(args.audio)
    diar = getattr(result, "speaker_diarization", result)
    exclusive = getattr(result, "exclusive_speaker_diarization", None)

    def annotation_to_segments(annotation):
        values = []
        for turn, _, speaker in annotation.itertracks(yield_label=True):
            values.append(
                {
                    "start_ms": int(round(float(turn.start) * 1000.0)),
                    "end_ms": int(round(float(turn.end) * 1000.0)),
                    "speaker": str(speaker),
                }
            )
        return values

    segments = annotation_to_segments(diar)
    exclusive_segments = annotation_to_segments(exclusive) if exclusive is not None else []
    observed_speakers = sorted({segment["speaker"] for segment in (exclusive_segments or segments)})

    out = {
        "schema_version": 1,
        "algorithm": "pyannote_byo_v1",
        "speaker_count": {
            "mode": mode,
            "exact_speakers": int(args.exact_speakers) if args.exact_speakers > 0 else None,
            "min_speakers": int(args.min_speakers) if args.min_speakers > 0 else None,
            "max_speakers": int(args.max_speakers) if args.max_speakers > 0 else None,
        },
        "observed_speakers": observed_speakers,
        "segments": segments,
        "exclusive_segments": exclusive_segments,
    }
    with open(args.output, "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=2)
        f.write("\n")


if __name__ == "__main__":
    main()
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Baseline,
    Pyannote,
}

impl Backend {
    fn id(self) -> &'static str {
        match self {
            Self::Baseline => BASELINE,
            Self::Pyannote => PYANNOTE,
        }
    }

    /// The value the job stores, as the SQLite desktop stored it.
    fn requested(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Pyannote => PYANNOTE,
        }
    }

    fn created_by(self) -> String {
        format!("diarize:{}", self.id())
    }
}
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

pub(crate) struct DesktopDiarizationPublication {
    track_id: String,
    path: PathBuf,
    media_path: String,
    source_track: SubtitleTrackRow,
    created_by: String,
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
        let backend = requested_backend(backend.as_deref()).map_err(|error| error.to_string())?;
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        let media_path = self.desktop_localization_media_path(item_id)?;
        localization_media_input(paths, &media_path)?;
        let source_track = self.desktop_diarization_track(item_id, source_track_id.trim())?;
        localization_profile_file(paths, &source_track.path)?;
        let speaker_count = speaker_count.unwrap_or_default();
        normalize_diarization_speaker_count(&speaker_count).map_err(|error| error.to_string())?;
        let mut params = DiarizeLocalV1Params::standalone(item_id.to_owned(), source_track.id.clone(), speaker_count);
        params.backend = Some(backend.requested().to_owned());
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
        let backend = requested_backend(params.backend.as_deref())?;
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
        // Either backend is checked before any audio is extracted.
        let runner = match backend {
            Backend::Baseline => Runner::Baseline(verified_baseline_python(paths)?),
            Backend::Pyannote => Runner::Pyannote(PyannoteSetup::load(paths)?),
        };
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
            match &runner {
                Runner::Baseline(python) => run_baseline(python, &directory, &audio, &speaker_count, canceled),
                Runner::Pyannote(setup) => run_pyannote(paths, setup, &directory, &audio, &speaker_count, canceled),
            }
        })();
        let _ = fs::remove_file(&audio);
        check_canceled(canceled)?;
        let diarization = diarization?;
        if diarization.schema_version != Some(1) || diarization.algorithm.as_deref() != Some(backend.id()) {
            return Err(EngineError::InstallFailed("Speaker detection returned an unexpected output format".into()));
        }
        // pyannote also reports turns in which exactly one speaker talks; a subtitle cue takes one
        // speaker, so those decide the labels when the backend supplies them.
        let (assignment_source, assignment_segments) = assignment_turns(&diarization);
        let labeled = assign_diarization_speakers(&source, assignment_segments);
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
        let mut report = diarization_report(
            backend, params.backend.as_deref(), &speaker_count, &diarization, assignment_source, assignment_segments,
            &labeled,
        );
        report["job_id"] = json!(work.id);
        report["item_id"] = json!(item_id);
        report["source_track_id"] = json!(source_track.id);
        report["output_track_id"] = json!(track_id);
        report["diarization_json_path"] = json!(directory.join("diarization.json").to_string_lossy());
        report["subtitle_json_path"] = json!(artifacts[0].to_string_lossy());
        persistence::atomic_write_text(
            &directory.join("diarization_report.json"),
            &format!("{}\n", serde_json::to_string_pretty(&report)?),
        )?;
        check_canceled(canceled)?;
        let [path, _, _] = artifacts;
        Ok(DesktopDiarizationPublication { track_id, path, media_path, source_track, created_by: backend.created_by() })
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
        binding["created_by"] = json!(format!("~{}", publication.created_by));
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

/// The backend a request names: nothing or `baseline` is the bundled one, `pyannote_byo_v1` (or
/// `pyannote`) the operator's own. Any other name is refused instead of silently run as baseline.
fn requested_backend(backend: Option<&str>) -> Result<Backend> {
    let backend = backend.unwrap_or("").trim();
    if backend.is_empty() || backend.eq_ignore_ascii_case("baseline") || backend.eq_ignore_ascii_case(BASELINE) {
        return Ok(Backend::Baseline);
    }
    if backend.eq_ignore_ascii_case(PYANNOTE) || backend.eq_ignore_ascii_case("pyannote") {
        return Ok(Backend::Pyannote);
    }
    Err(EngineError::InstallFailed(format!(
        "Unknown speaker detection backend {backend}; choose the bundled baseline or pyannote_byo_v1"
    )))
}

enum Runner {
    Baseline(PathBuf),
    Pyannote(PyannoteSetup),
}

/// The turns that label the subtitle cues, and which list of the output they are.
fn assignment_turns(diarization: &DiarizeLocalV1Output) -> (&'static str, &[crate::jobs::DiarizeLocalV1Segment]) {
    if diarization.exclusive_segments.is_empty() {
        ("segments", &diarization.segments)
    } else {
        ("exclusive_segments", &diarization.exclusive_segments)
    }
}

/// `diarization_report.json`: what was requested and what was observed, for either backend. The
/// caller adds the job, item, track and file identities.
fn diarization_report(
    backend: Backend, requested_backend: Option<&str>, speaker_count: &NormalizedDiarizationSpeakerCount,
    diarization: &DiarizeLocalV1Output, assignment_source: &str,
    assignment_segments: &[crate::jobs::DiarizeLocalV1Segment], labeled: &subtitles::SubtitleDocument,
) -> serde_json::Value {
    let mut observed_speakers: Vec<String> = assignment_segments.iter()
        .map(|segment| segment.speaker.trim().to_string()).filter(|speaker| !speaker.is_empty()).collect();
    observed_speakers.sort();
    observed_speakers.dedup();
    if observed_speakers.is_empty() && !diarization.observed_speakers.is_empty() {
        observed_speakers = diarization.observed_speakers.clone();
        observed_speakers.sort();
        observed_speakers.dedup();
    }
    let labeled_segment_count = labeled.segments.iter()
        .filter(|segment| segment.speaker.as_deref().map(str::trim).is_some_and(|speaker| !speaker.is_empty()))
        .count();
    let unlabeled_segment_count = labeled.segments.len().saturating_sub(labeled_segment_count);
    json!({
        "schema_version": 1,
        "backend": backend.id(),
        "algorithm": diarization.algorithm.as_deref().unwrap_or(backend.id()),
        "requested_backend": requested_backend.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("baseline"),
        "speaker_count": speaker_count,
        "script_speaker_count": &diarization.speaker_count,
        "assignment_source": assignment_source,
        "raw_turn_count": diarization.segments.len(),
        "exclusive_turn_count": diarization.exclusive_segments.len(),
        "assignment_turn_count": assignment_segments.len(),
        "observed_speakers": &observed_speakers,
        "observed_speaker_count": observed_speakers.len(),
        "subtitle_segment_count": labeled.segments.len(),
        "labeled_segment_count": labeled_segment_count,
        "unlabeled_segment_count": unlabeled_segment_count,
        "limitations": [
            "Current subtitle schema stores one speaker label per subtitle segment.",
            "Overlap/confidence ratios are not persisted yet."
        ],
    })
}

/// What the optional backend needs, read from the operator's settings before any work starts.
struct PyannoteSetup {
    python_exe: PathBuf,
    pipeline: String,
    token: Option<String>,
}

impl PyannoteSetup {
    fn load(paths: &AppPaths) -> Result<Self> {
        let status = crate::config::load_optional_diarization_backend_status(paths)?;
        if !status.config.enabled || status.config.backend.trim().to_lowercase() != PYANNOTE {
            return Err(EngineError::InstallFailed(
                "Optional diarization backend is not enabled/configured. Open Diagnostics -> Settings -> Optional diarization backend."
                    .to_string(),
            ));
        }
        let text = |value: &Option<String>| value.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
        let python_exe = text(&status.config.python_exe).map(PathBuf::from).ok_or_else(|| {
            EngineError::InstallFailed(
                "Optional diarization backend requires python_exe. Configure it in Diagnostics -> Settings -> Optional diarization backend."
                    .to_string(),
            )
        })?;
        if !python_exe.exists() {
            return Err(EngineError::InstallFailed(format!(
                "optional diarization python_exe not found: {}", python_exe.to_string_lossy()
            )));
        }
        let local_model = text(&status.config.local_model_path);
        let token = crate::config::read_optional_diarization_backend_token(paths)?;
        // A model folder on this machine needs no token; a model id is fetched with one.
        if local_model.is_none() && token.is_none() {
            return Err(EngineError::InstallFailed(
                "optional diarization backend token missing; set it in Diagnostics -> Settings -> Optional diarization backend."
                    .to_string(),
            ));
        }
        let pipeline = local_model.or_else(|| text(&status.config.model_id))
            .unwrap_or_else(|| PYANNOTE_DEFAULT_PIPELINE.to_string());
        Ok(Self { python_exe, pipeline, token })
    }
}

/// The pyannote child process: the SQLite runner's arguments and environment. The token travels
/// in the environment of the child only; it is never an argument and never logged.
fn pyannote_command(
    paths: &AppPaths, setup: &PyannoteSetup, script: &Path, audio: &Path, output: &Path,
    count: &NormalizedDiarizationSpeakerCount,
) -> std::process::Command {
    let mut command = cmd::command(&setup.python_exe);
    command.arg(script)
        .arg("--audio").arg(audio)
        .arg("--output").arg(output)
        .arg("--pipeline").arg(&setup.pipeline)
        .arg("--speaker-count-mode").arg(count.mode.as_str());
    for (option, value) in [
        ("--exact-speakers", count.exact_speakers),
        ("--min-speakers", count.min_speakers),
        ("--max-speakers", count.max_speakers),
    ] {
        if let Some(value) = value {
            command.arg(option).arg(value.to_string());
        }
    }
    command.env("PYTHONNOUSERSITE", "1")
        .env("XDG_CACHE_HOME", paths.cache_dir().join("python"))
        .env("HF_HOME", paths.python_models_dir().join("hf"))
        .env("HF_HUB_DISABLE_TELEMETRY", "1");
    if let Some(token) = setup.token.as_deref() {
        for key in ["HF_TOKEN", "HUGGINGFACE_HUB_TOKEN", "PYANNOTE_TOKEN"] {
            command.env(key, token);
        }
    }
    command
}

fn run_pyannote(
    paths: &AppPaths, setup: &PyannoteSetup, directory: &Path, audio: &Path,
    count: &NormalizedDiarizationSpeakerCount, canceled: &impl Fn() -> bool,
) -> Result<DiarizeLocalV1Output> {
    let script = directory.join("diarize_pyannote_byo_v1.py");
    let result = directory.join("diarization.json");
    fs::write(&script, PYANNOTE_SCRIPT)?;
    let mut command = pyannote_command(paths, setup, &script, audio, &result, count);
    command.current_dir(directory);
    let output = cmd::run_owned_output(&mut command, Duration::from_secs(crate::jobs::PYTHON_MODEL_JOB_TIMEOUT_SECS), canceled);
    check_canceled(canceled)?;
    let output = output?;
    if !output.status.success() {
        return Err(EngineError::ExternalToolFailed {
            tool:"pyannote diarization".into(), code:output.status.code(),
            stderr:String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(serde_json::from_slice(&fs::read(result)?)?)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::DiarizationSpeakerCountRequest;

    fn count(mode: &str, exact: Option<u32>, min: Option<u32>, max: Option<u32>) -> NormalizedDiarizationSpeakerCount {
        let request: DiarizationSpeakerCountRequest = serde_json::from_value(json!({
            "mode": mode, "exact_speakers": exact, "min_speakers": min, "max_speakers": max,
        })).unwrap();
        normalize_diarization_speaker_count(&request).unwrap()
    }

    fn setup(token: Option<&str>) -> PyannoteSetup {
        PyannoteSetup {
            python_exe: PathBuf::from("C:/byo/python.exe"),
            pipeline: PYANNOTE_DEFAULT_PIPELINE.to_string(),
            token: token.map(str::to_owned),
        }
    }

    fn arguments(command: &std::process::Command) -> Vec<String> {
        command.get_args().map(|argument| argument.to_string_lossy().into_owned()).collect()
    }

    fn environment(command: &std::process::Command) -> std::collections::BTreeMap<String, String> {
        command.get_envs().filter_map(|(key, value)| {
            Some((key.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned()))
        }).collect()
    }

    #[test]
    fn wp0354_the_request_names_its_backend_and_an_unknown_name_is_refused() {
        for name in [None, Some(""), Some("baseline"), Some("Baseline"), Some(BASELINE)] {
            assert_eq!(requested_backend(name).unwrap(), Backend::Baseline, "{name:?}");
        }
        for name in ["pyannote_byo_v1", "pyannote", " PYANNOTE_BYO_V1 "] {
            assert_eq!(requested_backend(Some(name)).unwrap(), Backend::Pyannote, "{name}");
        }
        assert!(requested_backend(Some("whisperx")).unwrap_err().to_string().contains("Unknown speaker detection backend whisperx"));
        assert_eq!((Backend::Pyannote.requested(), Backend::Baseline.requested()), ("pyannote_byo_v1", "baseline"));
        assert_eq!(Backend::Pyannote.created_by(), "diarize:pyannote_byo_v1");
        assert_eq!(Backend::Baseline.created_by(), "diarize:resemblyzer_partials_cluster_v1");
    }

    #[test]
    fn wp0354_pyannote_gets_exact_and_ranged_speaker_counts_and_its_token_only_in_the_environment() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("profile"));
        let (script, audio, output) = (Path::new("job/script.py"), Path::new("job/audio_16k.wav"), Path::new("job/diarization.json"));
        let head = ["job/script.py", "--audio", "job/audio_16k.wav", "--output", "job/diarization.json",
            "--pipeline", PYANNOTE_DEFAULT_PIPELINE, "--speaker-count-mode"].map(str::to_owned).to_vec();
        let args = |count: &NormalizedDiarizationSpeakerCount, token: Option<&str>| {
            arguments(&pyannote_command(&paths, &setup(token), script, audio, output, count))
                .into_iter().map(|argument| argument.replace('\\', "/")).collect::<Vec<_>>()
        };

        let auto = args(&count("auto", None, None, None), Some("hf_secret_token"));
        assert_eq!(auto, [head.clone(), vec!["auto".into()]].concat());
        let exact = args(&count("exact", Some(3), None, None), Some("hf_secret_token"));
        assert_eq!(exact, [head.clone(), ["exact", "--exact-speakers", "3"].map(str::to_owned).to_vec()].concat());
        let range = args(&count("range", None, Some(2), Some(5)), Some("hf_secret_token"));
        assert_eq!(range, [head.clone(), ["range", "--min-speakers", "2", "--max-speakers", "5"].map(str::to_owned).to_vec()].concat());
        assert!(!range.iter().any(|argument| argument.contains("hf_secret_token")), "the token is never an argument");

        let command = pyannote_command(&paths, &setup(Some("hf_secret_token")), script, audio, output, &count("auto", None, None, None));
        assert_eq!(command.get_program().to_string_lossy().replace('\\', "/"), "C:/byo/python.exe");
        let env = environment(&command);
        for key in ["HF_TOKEN", "HUGGINGFACE_HUB_TOKEN", "PYANNOTE_TOKEN"] {
            assert_eq!(env.get(key).map(String::as_str), Some("hf_secret_token"), "{key}");
        }
        assert_eq!(env.get("PYTHONNOUSERSITE").map(String::as_str), Some("1"));
        assert_eq!(env.get("HF_HUB_DISABLE_TELEMETRY").map(String::as_str), Some("1"));
        assert!(env["HF_HOME"].replace('\\', "/").ends_with("/hf"));
        assert!(env["XDG_CACHE_HOME"].replace('\\', "/").ends_with("/python"));
        let local = environment(&pyannote_command(&paths, &setup(None), script, audio, output, &count("auto", None, None, None)));
        assert!(!local.contains_key("HF_TOKEN"), "a local model folder runs without a token");

        // The script turns those arguments into the pipeline's own speaker-count options.
        for needle in [
            "kwargs[\"num_speakers\"] = int(args.exact_speakers)",
            "kwargs[\"min_speakers\"] = int(args.min_speakers)",
            "kwargs[\"max_speakers\"] = int(args.max_speakers)",
            "\"algorithm\": \"pyannote_byo_v1\"",
            "\"exclusive_segments\": exclusive_segments",
        ] {
            assert!(PYANNOTE_SCRIPT.contains(needle), "{needle}");
        }
    }

    #[test]
    fn wp0354_the_optional_backend_must_be_configured_before_any_work_starts() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("profile"));
        let error = |paths: &AppPaths| PyannoteSetup::load(paths).err().map(|error| error.to_string()).unwrap_or_default();
        assert!(error(&paths).contains("Optional diarization backend is not enabled/configured"), "{}", error(&paths));
        let config_path = paths.diarization_optional_backend_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let write = |config: serde_json::Value| fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        write(json!({"enabled": true, "backend": "pyannote_byo_v1", "python_exe": null, "model_id": null, "local_model_path": null}));
        assert!(error(&paths).contains("requires python_exe"), "{}", error(&paths));
        let missing = directory.path().join("no_such_python.exe");
        write(json!({"enabled": true, "backend": "pyannote_byo_v1", "python_exe": missing, "model_id": null, "local_model_path": null}));
        assert!(error(&paths).contains("python_exe not found"), "{}", error(&paths));
        let python = directory.path().join("python.exe");
        fs::write(&python, b"").unwrap();
        write(json!({"enabled": true, "backend": "pyannote_byo_v1", "python_exe": python, "model_id": null, "local_model_path": null}));
        assert!(error(&paths).contains("token missing"), "a model id needs the operator's token: {}", error(&paths));
        write(json!({"enabled": true, "backend": "pyannote_byo_v1", "python_exe": python, "model_id": "org/model",
            "local_model_path": directory.path().join("model")}));
        let setup = PyannoteSetup::load(&paths).unwrap();
        assert_eq!(setup.pipeline, directory.path().join("model").to_string_lossy(), "a local model folder wins and needs no token");
        assert!(setup.token.is_none());
        let token_path = paths.diarization_optional_backend_token_path();
        fs::create_dir_all(token_path.parent().unwrap()).unwrap();
        fs::write(&token_path, "hf_secret_token\n").unwrap();
        write(json!({"enabled": true, "backend": "pyannote_byo_v1", "python_exe": python, "model_id": null, "local_model_path": null}));
        let setup = PyannoteSetup::load(&paths).unwrap();
        assert_eq!((setup.pipeline.as_str(), setup.token.as_deref()), (PYANNOTE_DEFAULT_PIPELINE, Some("hf_secret_token")));
    }

    fn document(speakers: &[Option<&str>]) -> subtitles::SubtitleDocument {
        serde_json::from_value(json!({
            "schema_version": 1, "kind": "source", "lang": "ja",
            "segments": speakers.iter().enumerate().map(|(index, speaker)| json!({
                "index": index + 1, "start_ms": index * 1000, "end_ms": index * 1000 + 900,
                "text": format!("line {index}"), "speaker": speaker,
            })).collect::<Vec<_>>(),
        })).unwrap()
    }

    #[test]
    fn wp0354_the_report_records_what_was_requested_and_what_was_observed() {
        let output: DiarizeLocalV1Output = serde_json::from_value(json!({
            "schema_version": 1, "algorithm": "pyannote_byo_v1",
            "speaker_count": {"mode": "range", "exact_speakers": null, "min_speakers": 2, "max_speakers": 4},
            "observed_speakers": ["SPEAKER_00", "SPEAKER_01"],
            "segments": [
                {"start_ms": 0, "end_ms": 1500, "speaker": "SPEAKER_00"},
                {"start_ms": 1200, "end_ms": 2000, "speaker": "SPEAKER_01"},
                {"start_ms": 2000, "end_ms": 2900, "speaker": "SPEAKER_02"},
            ],
            "exclusive_segments": [
                {"start_ms": 0, "end_ms": 1000, "speaker": "SPEAKER_00"},
                {"start_ms": 1000, "end_ms": 2000, "speaker": "SPEAKER_01"},
            ],
        })).unwrap();
        let (source, turns) = assignment_turns(&output);
        assert_eq!((source, turns.len()), ("exclusive_segments", 2), "single-speaker turns label the cues when supplied");
        let labeled = assign_diarization_speakers(&document(&[None, None, None]), turns);
        let requested = count("range", None, Some(2), Some(4));
        let report = diarization_report(Backend::Pyannote, Some("pyannote"), &requested, &output, source, turns, &labeled);
        assert_eq!(report["backend"], "pyannote_byo_v1");
        assert_eq!(report["algorithm"], "pyannote_byo_v1");
        assert_eq!(report["requested_backend"], "pyannote");
        assert_eq!(report["speaker_count"], json!({"mode": "range", "exact_speakers": null, "min_speakers": 2, "max_speakers": 4}));
        assert_eq!(report["script_speaker_count"]["max_speakers"], 4);
        assert_eq!(report["assignment_source"], "exclusive_segments");
        assert_eq!((report["raw_turn_count"].as_u64(), report["exclusive_turn_count"].as_u64(), report["assignment_turn_count"].as_u64()),
            (Some(3), Some(2), Some(2)));
        assert_eq!(report["observed_speakers"], json!(["SPEAKER_00", "SPEAKER_01"]));
        assert_eq!(report["observed_speaker_count"], 2);
        assert_eq!((report["subtitle_segment_count"].as_u64(), report["labeled_segment_count"].as_u64(),
            report["unlabeled_segment_count"].as_u64()), (Some(3), Some(2), Some(1)), "the third cue overlaps no turn");
        assert_eq!(report["limitations"].as_array().map(Vec::len), Some(2));

        // The bundled backend reports no single-speaker turns: its ordinary turns label the cues.
        let baseline: DiarizeLocalV1Output = serde_json::from_value(json!({
            "schema_version": 1, "algorithm": BASELINE, "speaker_count": {"mode": "exact", "exact_speakers": 1},
            "observed_speakers": ["S1"], "segments": [{"start_ms": 0, "end_ms": 3000, "speaker": "S1"}],
        })).unwrap();
        let (source, turns) = assignment_turns(&baseline);
        let labeled = assign_diarization_speakers(&document(&[None, None, None]), turns);
        let report = diarization_report(Backend::Baseline, None, &count("exact", Some(1), None, None), &baseline, source, turns, &labeled);
        assert_eq!((report["assignment_source"].as_str(), report["requested_backend"].as_str(), report["backend"].as_str()),
            (Some("segments"), Some("baseline"), Some(BASELINE)));
        assert_eq!((report["observed_speaker_count"].as_u64(), report["unlabeled_segment_count"].as_u64()), (Some(1), Some(0)));
    }

    /// The real script, argument parsing and output file with a stand-in `pyannote.audio` module:
    /// everything of the backend except pyannote itself. Needs a Python interpreter.
    #[test]
    #[ignore = "needs a Python 3 interpreter: set VOXVULGI_TEST_PYTHON or have `python` on PATH"]
    fn wp0354_l5_the_pyannote_script_runs_end_to_end_against_a_stand_in_pipeline() {
        let python = std::env::var_os("VOXVULGI_TEST_PYTHON").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("python"));
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let package = root.join("stand_in").join("pyannote");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("__init__.py"), "").unwrap();
        // Records the options the script passed and answers two speakers.
        fs::write(package.join("audio.py"), r#"
import json, os

class _Turn:
    def __init__(self, start, end):
        self.start, self.end = start, end

class _Annotation:
    def __init__(self, rows):
        self._rows = rows
    def itertracks(self, yield_label=False):
        for start, end, speaker in self._rows:
            yield _Turn(start, end), None, speaker

class _Result:
    def __init__(self):
        self.speaker_diarization = _Annotation([(0.0, 1.5, "SPEAKER_00"), (1.2, 2.0, "SPEAKER_01")])
        self.exclusive_speaker_diarization = _Annotation([(0.0, 1.0, "SPEAKER_00"), (1.0, 2.0, "SPEAKER_01")])

class Pipeline:
    @classmethod
    def from_pretrained(cls, pipeline_id, token=None):
        instance = cls()
        instance.pipeline_id, instance.token = pipeline_id, token
        return instance
    def __call__(self, audio, **kwargs):
        with open(os.environ["VV_STAND_IN_RECEIPT"], "w", encoding="utf-8") as receipt:
            json.dump({"pipeline": self.pipeline_id, "token_seen": self.token is not None, "audio": audio, "kwargs": kwargs}, receipt)
        return _Result()
"#).unwrap();
        let paths = AppPaths::new(root.join("profile"));
        let setup = PyannoteSetup { python_exe: python, pipeline: "local/model".into(), token: Some("hf_secret_token".into()) };
        let job = root.join("job");
        fs::create_dir_all(&job).unwrap();
        let audio = job.join("audio_16k.wav");
        fs::write(&audio, b"RIFF").unwrap();
        let receipt = root.join("receipt.json");
        // The child inherits these two; the command itself sets neither.
        std::env::set_var("PYTHONPATH", root.join("stand_in"));
        std::env::set_var("VV_STAND_IN_RECEIPT", &receipt);
        let run = |count: &NormalizedDiarizationSpeakerCount| {
            let output = run_pyannote(&paths, &setup, &job, &audio, count, &|| false).unwrap();
            let seen: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
            (output, seen)
        };
        let (output, seen) = run(&count("exact", Some(3), None, None));
        assert_eq!(seen["kwargs"], json!({"num_speakers": 3}));
        assert_eq!((seen["pipeline"].as_str(), seen["token_seen"].as_bool()), (Some("local/model"), Some(true)));
        assert_eq!((output.schema_version, output.algorithm.as_deref()), (Some(1), Some("pyannote_byo_v1")));
        assert_eq!((output.segments.len(), output.exclusive_segments.len()), (2, 2));
        assert_eq!(output.observed_speakers, ["SPEAKER_00", "SPEAKER_01"]);
        assert_eq!(output.speaker_count.as_ref().unwrap()["exact_speakers"], 3);
        let (_, seen) = run(&count("range", None, Some(2), Some(5)));
        assert_eq!(seen["kwargs"], json!({"min_speakers": 2, "max_speakers": 5}));
        let (output, seen) = run(&count("auto", None, None, None));
        assert_eq!(seen["kwargs"], json!({}));
        let (source, turns) = assignment_turns(&output);
        let labeled = assign_diarization_speakers(&document(&[None, None, None]), turns);
        let report = diarization_report(Backend::Pyannote, Some("pyannote_byo_v1"), &count("auto", None, None, None), &output, source, turns, &labeled);
        assert_eq!((report["assignment_source"].as_str(), report["observed_speaker_count"].as_u64(),
            report["labeled_segment_count"].as_u64(), report["unlabeled_segment_count"].as_u64()),
            (Some("exclusive_segments"), Some(2), Some(2), Some(1)));
        assert!(job.join("diarize_pyannote_byo_v1.py").is_file() && job.join("diarization.json").is_file());
        std::env::remove_var("PYTHONPATH");
        std::env::remove_var("VV_STAND_IN_RECEIPT");
    }
}
