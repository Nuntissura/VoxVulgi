use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{localization_output_mode, normalize_diarization_speaker_count, normalize_lang_tag,
    JobRow, LocalizationRunQueueSummary, LocalizationRunRequest};
use crate::library::LibraryItem;
use crate::paths::AppPaths;
use crate::subtitle_tracks::SubtitleTrackRow;
use crate::surreal_desktop_dub::{DesktopDubMixOptions, DesktopDubMuxOptions};
use crate::surreal_desktop_localization::{identifier_binding, localization_media_input};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, result_rows};

const ATTACH_STAGE: &str = r#"
LET $run_record = type::record('trial_localization_run', $native_localization_batch);
LET $new_job = type::record('job', $native_localization_job);
LET $active = type::record('trial_localization_active_run', $new_job.item_id);
LET $previous = $native_localization_previous;
IF $new_job.batch_id != $native_localization_batch OR $new_job.status != 'queued' {
    THROW 'Localization stage admission did not create the expected job';
};
IF $previous = NULL {
    IF $active.run_id != NONE { THROW 'A Localization run for this item is already active'; };
    CREATE $run_record SET vv_id=$native_localization_batch, item_id=$new_job.item_id,
        job_id=$native_localization_job, stage=$native_localization_stage, state='active',
        request_json=string::slice($native_localization_request, 1), updated_at_ms=$native_localization_now RETURN NONE;
    CREATE $active SET run_id=$native_localization_batch, job_id=$native_localization_job RETURN NONE;
} ELSE {
    LET $completed = type::record('job', $previous);
    IF $run_record.state != 'active' OR $run_record.job_id != $previous
        OR $active.run_id != $native_localization_batch OR $active.job_id != $previous
        OR $completed.status != 'succeeded' OR $completed.item_id != $new_job.item_id
        OR $completed.batch_id != $native_localization_batch {
        THROW 'The previous Localization stage no longer owns this run';
    };
    UPDATE $run_record SET job_id=$native_localization_job, stage=$native_localization_stage,
        updated_at_ms=$native_localization_now RETURN NONE;
    UPDATE $active SET job_id=$native_localization_job RETURN NONE;
};
"#;

#[derive(Clone)]
pub(crate) struct LocalizationStageContext {
    pub(crate) batch_id: String,
    pub(crate) previous_job_id: Option<String>,
    request: LocalizationRunRequest,
}

pub(crate) fn enqueue_localization_stage(
    store: &SurrealTrial,
    sql: &str,
    mut vars: Value,
    job_id: &str,
    item_id: &str,
    stage: &str,
    context: Option<&LocalizationStageContext>,
) -> Result<Vec<Value>, String> {
    let Some(context) = context else {
        vars["native_localization_batch"] = Value::Null;
        let _writer = store.lock_trial_work()?;
        return store.query(sql, vars);
    };
    if context.request.item_id != item_id {
        return Err("Localization run does not own this item".into());
    }
    vars["native_localization_batch"] = json!(context.batch_id);
    vars["native_localization_job"] = json!(job_id);
    vars["native_localization_previous"] = json!(context.previous_job_id);
    vars["native_localization_stage"] = json!(stage);
    vars["native_localization_request"] = json!(format!("~{}", serde_json::to_string(&context.request)
        .map_err(|error| error.to_string())?));
    vars["native_localization_now"] = json!(now_ms());
    let admission = sql.trim_end().strip_suffix("COMMIT TRANSACTION;")
        .ok_or("Localization stage is missing its atomic admission boundary")?;
    let _writer = store.lock_trial_work()?;
    store.query(&format!("{admission}{ATTACH_STAGE}\nCOMMIT TRANSACTION;"), vars)
}

const READY_RUNS: &str = r#"
SELECT run_id, job_id, job.status AS job_status, job.error AS job_error,
    (job.native_localization_track_id ?? job.dub_artifact.source_track_id) AS output_track_id,
    run.stage AS stage, run.request_json AS request_json, run.updated_at_ms AS updated_at_ms
FROM (SELECT run_id, job_id, type::record('job', job_id).* AS job,
    type::record('trial_localization_run', run_id).* AS run FROM trial_localization_active_run)
WHERE job.status IN ['succeeded','failed','canceled'] AND run.state='active'
ORDER BY updated_at_ms, run_id LIMIT 8;
"#;

const PREPARE_RUNS: &str = r#"
DEFINE TABLE IF NOT EXISTS trial_localization_run SCHEMALESS;
DEFINE TABLE IF NOT EXISTS trial_localization_active_run SCHEMALESS;
DEFINE TABLE IF NOT EXISTS localization_preview_publication SCHEMALESS;
DEFINE TABLE IF NOT EXISTS localization_preview_active SCHEMALESS;
DEFINE TABLE IF NOT EXISTS item_speaker SCHEMALESS;
"#;

const FINISH_RUN: &str = r#"
BEGIN TRANSACTION;
LET $run = type::record('trial_localization_run', $run_id);
LET $active = type::record('trial_localization_active_run', $run.item_id);
IF $run.state='active' AND $run.job_id=$job_id AND $active.run_id=$run_id AND $active.job_id=$job_id {
    LET $reason = IF $error = NULL { NULL } ELSE { string::slice($error, 1) };
    UPDATE $run SET state=$state, error=$reason,
        updated_at_ms=$now RETURN NONE;
    IF $reason != NULL {
        UPDATE type::record('job', $job_id) SET native_localization_continuation = { state:$state, reason:$reason }
            WHERE status='succeeded' RETURN NONE;
    };
    DELETE $active RETURN NONE;
};
COMMIT TRANSACTION;
"#;

#[derive(Deserialize)]
struct ReadyRun {
    run_id: String,
    job_id: String,
    job_status: String,
    job_error: Option<String>,
    output_track_id: Option<String>,
    stage: String,
    request_json: String,
}

impl ReadyRun {
    fn review_or_finish(&self, request: &LocalizationRunRequest, final_stage: &'static str) -> Result<NextStage, String> {
        if request.queue_qc {
            let track = self.output_track_id.clone().ok_or("The dub has no selected subtitle track for quality review")?;
            Ok(NextStage::QualityReport(track))
        } else if request.queue_export_pack {
            Ok(NextStage::ExportPack)
        } else {
            Ok(NextStage::Done(final_stage))
        }
    }
}

const ACTIVE_RUN: &str = r#"
LET $item = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT run_id, job_id, type::record('trial_localization_run', run_id).stage AS stage
FROM ONLY type::record('trial_localization_active_run', $item);
"#;

#[derive(Deserialize)]
struct ActiveRun {
    run_id: String,
    job_id: String,
    stage: String,
}

enum NextStage {
    Asr,
    Translate(String),
    Diarize(String),
    VoiceReferences { track_id: String, speaker_keys: Vec<String> },
    Dub(String),
    Separation,
    Mix,
    Mux,
    QualityReport(String),
    ExportPack,
    Done(&'static str),
    VoicePlan(String),
    /// The run reached dubbing and the voice pack is not installed: install it, then continue.
    VoiceSetup,
}

/// Stage of a run that waits for its voice pack install.
pub(crate) const VOICE_SETUP_STAGE: &str = "voice_setup";
const VOICE_SETUP_NOTE: &str = "Voice cloning needs a one-time setup. VoxVulgi queued it and will continue this localization run automatically when setup finishes.";

/// SQLite `localization_resume_request_for_dub`: the request the voice pack install restarts the
/// run with. Subtitles exist by then, so it asks for the dub and keeps the run's own choices.
fn localization_resume_request_for_dub(request: &LocalizationRunRequest) -> LocalizationRunRequest {
    LocalizationRunRequest {
        item_id: request.item_id.clone(),
        asr_lang: None,
        separation_backend: request.separation_backend.clone(),
        output_mode: Some("dub".to_string()),
        queue_export_pack: request.queue_export_pack,
        queue_qc: request.queue_qc,
        speaker_count: request.speaker_count.clone(),
    }
}

impl NextStage {
    fn key(&self) -> &'static str {
        match self {
            Self::Asr => "asr",
            Self::Translate(_) => "translate",
            Self::Diarize(_) => "diarize",
            Self::VoiceReferences { .. } => "voice_references",
            Self::Dub(_) => "dub",
            Self::Separation => "separation",
            Self::Mix => "mix",
            Self::Mux => "mux",
            Self::QualityReport(_) => "qc",
            Self::ExportPack => "export_pack",
            Self::Done(stage) => stage,
            Self::VoicePlan(_) => "voice_plan",
            Self::VoiceSetup => VOICE_SETUP_STAGE,
        }
    }
}

impl SurrealTrial {
    pub fn prepare_desktop_localization_runs(&self) -> Result<(), String> {
        let _writer = self.lock_trial_work()?;
        self.query(PREPARE_RUNS, json!({}))?;
        Ok(())
    }

    pub fn desktop_enqueue_dub_standalone(&self, paths: &AppPaths, item_id: String, source_track_id: String) -> Result<JobRow, String> {
        self.desktop_enqueue_dub_voice_preserving_v1(paths, item_id, source_track_id, None, None)
    }

    pub fn desktop_enqueue_mix_standalone(&self, paths: &AppPaths, item_id: String, options: DesktopDubMixOptions) -> Result<JobRow, String> {
        self.desktop_enqueue_mix_dub_preview_v1(paths, item_id, options, None, None)
    }

    pub fn desktop_enqueue_mux_standalone(&self, paths: &AppPaths, item_id: String, options: DesktopDubMuxOptions) -> Result<JobRow, String> {
        self.desktop_enqueue_mux_dub_preview_v1(paths, item_id, options, None, None)
    }

    pub fn desktop_enqueue_separation_standalone(&self, paths: &AppPaths, item_id: String, backend: &str) -> Result<JobRow, String> {
        self.desktop_enqueue_dub_separation(paths, item_id, Some(backend.to_owned()), None)
    }

    pub fn desktop_enqueue_localization_qc_standalone(
        &self, paths: &AppPaths, item_id: String, track_id: String, variant_label: Option<String>,
    ) -> Result<JobRow, String> {
        self.desktop_enqueue_localization_qc(paths, item_id, track_id, variant_label, None)
    }

    pub fn desktop_enqueue_localization_export_pack_standalone(
        &self, paths: &AppPaths, item_id: String,
    ) -> Result<JobRow, String> {
        self.desktop_enqueue_localization_export_pack(paths, item_id, None)
    }

    pub fn desktop_start_localization_run(
        &self, paths: &AppPaths, request: LocalizationRunRequest,
    ) -> Result<LocalizationRunQueueSummary, String> {
        self.desktop_start_localization_run_in_batch(paths, request, Uuid::new_v4().to_string())
    }

    /// Starts a run whose stages join an existing job batch, such as the import that created the item.
    pub(crate) fn desktop_start_localization_run_in_batch(
        &self, paths: &AppPaths, mut request: LocalizationRunRequest, batch_id: String,
    ) -> Result<LocalizationRunQueueSummary, String> {
        request.item_id = request.item_id.trim().to_owned();
        request.output_mode = Some(localization_output_mode(request.output_mode.as_deref())
            .map_err(|error| error.to_string())?);
        request.asr_lang = request.asr_lang.as_deref().map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
            .map(str::to_owned);
        normalize_diarization_speaker_count(&request.speaker_count).map_err(|error| error.to_string())?;
        let item = self.desktop_run_item(&request.item_id)?;
        localization_media_input(paths, &item.media_path)?;
        let tracks = self.desktop_localization_tracks(&item.id)?;
        let source = tracks.iter().filter(|track| track.kind == "source").max_by_key(|track| track.version);
        let translated = tracks.iter().filter(|track| english_translation(track)).max_by_key(|track| track.version);
        let source_track_id = source.map(|track| track.id.clone());
        let translated_track_id = translated.map(|track| track.id.clone());
        let active = self.query(ACTIVE_RUN, identifier_binding(&item.id))?;
        if let Some(active) = active.get(1).filter(|value| !value.is_null()) {
            let active: ActiveRun = serde_json::from_value(active.clone()).map_err(|error| error.to_string())?;
            return Ok(LocalizationRunQueueSummary {
                batch_id:active.run_id, item_id:item.id, title:item.title, stage:active.stage,
                source_track_id, translated_track_id,
                queued_jobs:self.desktop_jobs_by_exact_ids(std::iter::once(active.job_id.as_str()))?,
                notes:vec!["This item already has an active Localization run.".into()],
            });
        }
        let next = match translated.or(source) {
            Some(track) => self.desktop_next_localization_track(paths, &request, track, true)?,
            None => NextStage::Asr,
        };
        let context = LocalizationStageContext { batch_id, previous_job_id:None, request };
        let stage = next.key().to_owned();
        let mut notes = Vec::new();
        let queued_jobs = match next {
            NextStage::Done(_) => { notes.push("English subtitles are ready.".into()); Vec::new() }
            NextStage::VoicePlan(reason) => { notes.push(reason); Vec::new() }
            next => {
                if matches!(next, NextStage::VoiceSetup) { notes.push(VOICE_SETUP_NOTE.into()); }
                vec![self.enqueue_desktop_run_stage(paths, next, &context)?]
            }
        };
        Ok(LocalizationRunQueueSummary {
            batch_id:context.batch_id, item_id:item.id, title:item.title, stage,
            source_track_id, translated_track_id, queued_jobs, notes,
        })
    }

    pub(crate) fn advance_desktop_localization_runs(&self, paths: &AppPaths) -> Result<(), String> {
        let gate = self.query("RETURN meta:surreal_desktop_dispatch_allowed.value = '1' AND meta:jobs_queue_paused.value != '1';", json!({}))?;
        if gate.first().and_then(Value::as_bool) != Some(true) { return Ok(()); }
        let values = self.query(READY_RUNS, json!({}))?;
        for value in result_rows(&values, 0)? {
            let run: ReadyRun = serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
            if run.job_status != "succeeded" {
                self.finish_desktop_localization_run(&run, &run.job_status, run.job_error.as_deref())?;
                continue;
            }
            let request: LocalizationRunRequest = serde_json::from_str(&run.request_json)
                .map_err(|error| format!("Saved Localization request is invalid: {error}"))?;
            let context = LocalizationStageContext {
                batch_id:run.run_id.clone(), previous_job_id:Some(run.job_id.clone()), request,
            };
            let next = self.desktop_next_run_stage(paths, &run, &context);
            match next {
                Ok(NextStage::Done(_)) => self.finish_desktop_localization_run(&run, "succeeded", None)?,
                Ok(NextStage::VoicePlan(reason)) => self.finish_desktop_localization_run(&run, "voice_plan", Some(&reason))?,
                Ok(next) => {
                    if let Err(error) = self.enqueue_desktop_run_stage(paths, next, &context) {
                        // Keep the exact prior stage current after a transport failure so startup can retry the admission.
                        if error.starts_with("SurrealDB request failed") { return Err(error); }
                        self.finish_desktop_localization_run(&run, "failed", Some(&error))?;
                    }
                }
                Err(error) if error.starts_with("SurrealDB request failed") => return Err(error),
                Err(error) => self.finish_desktop_localization_run(&run, "failed", Some(&error))?,
            }
        }
        Ok(())
    }

    fn desktop_run_item(&self, id: &str) -> Result<LibraryItem, String> {
        if id.is_empty() { return Err("item_id is required".into()); }
        self.desktop_get_library_items(&[id.to_owned()])?.pop().ok_or_else(|| "Localization item not found".into())
    }

    fn desktop_next_localization_track(
        &self, paths: &AppPaths, request: &LocalizationRunRequest, track: &SubtitleTrackRow,
        generate_references: bool,
    ) -> Result<NextStage, String> {
        if track.item_id != request.item_id { return Err("Localization track does not belong to this run".into()); }
        let doc = self.desktop_localization_load_track(paths, &track.id)?;
        if crate::subtitles::usable_segment_count(&doc) == 0 {
            return Err("The selected subtitle track has no usable segments".into());
        }
        if !english_translation(track) { return Ok(NextStage::Translate(track.id.clone())); }
        if request.output_mode.as_deref() == Some("subtitles") { return Ok(NextStage::Done("subtitles")); }
        let speakers: BTreeSet<_> = doc.segments.iter().filter(|segment| !segment.text.trim().is_empty())
            .filter_map(|segment| segment.speaker.as_deref().map(str::trim).filter(|speaker| !speaker.is_empty()))
            .collect();
        if speakers.is_empty() { return Ok(NextStage::Diarize(track.id.clone())); }
        let settings = self.desktop_localization_speakers(&request.item_id)?;
        let missing: Vec<_> = speakers.into_iter().filter(|speaker| !settings.iter().any(|setting| {
            setting.speaker_key == *speaker && (setting.render_mode.as_deref() == Some("standard_tts")
                || setting.tts_voice_profile_paths.iter().any(|path| !path.trim().is_empty())
                || setting.tts_voice_profile_path.as_deref().is_some_and(|path| !path.trim().is_empty()))
        })).collect();
        if !missing.is_empty() {
            if generate_references {
                return Ok(NextStage::VoiceReferences { track_id: track.id.clone(),
                    speaker_keys: missing.into_iter().map(str::to_owned).collect() });
            }
            return Ok(NextStage::VoicePlan(format!("Set up voice references or standard speech for {}.", missing.join(", "))));
        }
        // SQLite `queue_dub_or_voice_setup_for_localization`: without its voice pack the dub
        // cannot render, so the run installs the pack first and continues by itself.
        let plan = self.desktop_localization_voice_plan(&request.item_id)?;
        if !crate::jobs::dub_render::managed_voice_backend_installed(paths, plan.as_ref()) {
            return Ok(NextStage::VoiceSetup);
        }
        Ok(NextStage::Dub(track.id.clone()))
    }

    /// The stage after a finished voice pack install: the run is evaluated again from the item's
    /// newest subtitles, as a restarted run is. A pack that is still missing ends the run with
    /// the reason instead of installing again.
    fn desktop_stage_after_voice_setup(&self, paths: &AppPaths, request: &LocalizationRunRequest) -> Result<NextStage, String> {
        let tracks = self.desktop_localization_tracks(&request.item_id)?;
        let source = tracks.iter().filter(|track| track.kind == "source").max_by_key(|track| track.version);
        let translated = tracks.iter().filter(|track| english_translation(track)).max_by_key(|track| track.version);
        let track = translated.or(source).ok_or("The Localization run has no subtitles to dub after voice setup")?;
        match self.desktop_next_localization_track(paths, request, track, true)? {
            NextStage::VoiceSetup => Err(
                "Voice cloning setup finished, but its voice pack is still not installed. Open Diagnostics, check the voice cloning pack, then start Localization again.".into(),
            ),
            next => Ok(next),
        }
    }

    fn desktop_next_run_stage(&self, paths: &AppPaths, run: &ReadyRun, context: &LocalizationStageContext) -> Result<NextStage, String> {
        match run.stage.as_str() {
            "asr" | "translate" | "diarize" | "voice_references" => {
                let id = run.output_track_id.as_deref().ok_or("Localization stage did not publish a subtitle track")?;
                let track = self.desktop_localization_track(id)?.ok_or("Localization output track was not found")?;
                let next = self.desktop_next_localization_track(paths, &context.request, &track,
                    run.stage != "voice_references")?;
                if run.stage == "diarize" && matches!(next, NextStage::Diarize(_)) {
                    return Err("Speaker detection did not label the translated subtitles".into());
                }
                Ok(next)
            }
            "dub" => Ok(if self.desktop_run_item(&context.request.item_id)?.video_codec.is_some() {
                NextStage::Separation
            } else { NextStage::Mix }),
            "separation" => Ok(NextStage::Mix),
            "mix" => Ok(if self.desktop_run_item(&context.request.item_id)?.video_codec.is_some() {
                NextStage::Mux
            } else { run.review_or_finish(&context.request, "mix")? }),
            "mux" => run.review_or_finish(&context.request, "mux"),
            VOICE_SETUP_STAGE => self.desktop_stage_after_voice_setup(paths, &context.request),
            "qc" if context.request.queue_export_pack => Ok(NextStage::ExportPack),
            "qc" => Ok(NextStage::Done("qc")),
            "export_pack" => Ok(NextStage::Done("export_pack")),
            _ => Err("Unknown saved Localization stage".into()),
        }
    }

    fn enqueue_desktop_run_stage(&self, paths: &AppPaths, stage: NextStage, context: &LocalizationStageContext) -> Result<JobRow, String> {
        let item = context.request.item_id.clone();
        match stage {
            NextStage::Asr => self.desktop_enqueue_asr_stage(paths, item, context.request.asr_lang.clone(), Some(context)),
            NextStage::Translate(track) => self.desktop_enqueue_translation_stage(paths, item, track, Some(context)),
            NextStage::Diarize(track) => self.desktop_enqueue_diarization_stage(paths, item, track, None,
                Some(context.request.speaker_count.clone()), Some(context)),
            NextStage::VoiceReferences { track_id, speaker_keys } =>
                self.desktop_enqueue_source_voice_references(paths, item, track_id, speaker_keys, Some(context)),
            NextStage::Dub(track) => self.desktop_enqueue_dub_voice_preserving_v1(paths, item, track, None, Some(context)),
            NextStage::Separation => self.desktop_enqueue_dub_separation(paths, item, context.request.separation_backend.clone(), Some(context)),
            NextStage::Mix => self.desktop_enqueue_mix_dub_preview_v1(paths, item, DesktopDubMixOptions::default(), None, Some(context)),
            NextStage::Mux => self.desktop_enqueue_mux_dub_preview_v1(paths, item, DesktopDubMuxOptions::default(), None, Some(context)),
            NextStage::QualityReport(track) => self.desktop_enqueue_localization_qc(paths, item, track, None, Some(context)),
            NextStage::ExportPack => self.desktop_enqueue_localization_export_pack(paths, item, Some(context)),
            NextStage::VoiceSetup => self.desktop_enqueue_voice_setup_for_localization(
                &item, localization_resume_request_for_dub(&context.request), context,
            ),
            NextStage::Done(_) | NextStage::VoicePlan(_) => Err("Localization stage does not queue work".into()),
        }
    }

    fn finish_desktop_localization_run(&self, run: &ReadyRun, state: &str, error: Option<&str>) -> Result<(), String> {
        let _writer = self.lock_trial_work()?;
        self.query(FINISH_RUN, json!({
            "run_id":run.run_id, "job_id":run.job_id, "state":state,
            "error":error.map(|value| format!("~{value}")), "now":now_ms(),
        }))?;
        Ok(())
    }
}

fn english_translation(track: &SubtitleTrackRow) -> bool {
    track.kind == "translated" && normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0354_the_voice_setup_restart_request_asks_for_the_dub_and_keeps_the_run_choices() {
        let request: LocalizationRunRequest = serde_json::from_value(json!({
            "item_id": "item-1", "asr_lang": "ja", "separation_backend": "demucs", "output_mode": "subtitles",
            "queue_export_pack": true, "queue_qc": true,
            "speaker_count": {"mode": "exact", "exact_speakers": 2},
        })).unwrap();
        let resume = localization_resume_request_for_dub(&request);
        assert_eq!(resume.item_id, "item-1");
        assert_eq!(resume.asr_lang, None, "subtitles exist when the dub is reached");
        assert_eq!(resume.output_mode.as_deref(), Some("dub"));
        assert_eq!(resume.separation_backend.as_deref(), Some("demucs"));
        assert!(resume.queue_export_pack && resume.queue_qc);
        assert_eq!(serde_json::to_value(&resume.speaker_count).unwrap(), serde_json::to_value(&request.speaker_count).unwrap());
        assert_eq!(NextStage::VoiceSetup.key(), "voice_setup");
    }
}

#[cfg(all(test, windows))]
mod store_tests {
    use super::*;
    use crate::jobs::dub_render::VOICE_BACKEND_INSTALLED_FOR_TEST;
    use crate::surreal_desktop_localization::{localization_record_key, DesktopSpeakerUpdate};
    use crate::surreal_lost_behaviour_store_tests::with_native_store;
    use std::path::Path;

    /// An item with media, an English translation whose one speaker has standard speech: the
    /// next stage of its run is the dub.
    fn ready_for_dub(store: &SurrealTrial, paths: &AppPaths, root: &Path, item_id: &str) -> String {
        let media = root.join("media").join(format!("{item_id}.mkv"));
        std::fs::create_dir_all(media.parent().unwrap()).unwrap();
        std::fs::write(&media, b"not real media; the run only checks that the file exists").unwrap();
        let track_id = format!("{item_id}-translated");
        let track_path = paths.base_dir.join("derived").join("items").join(item_id).join("translate").join("track.json");
        std::fs::create_dir_all(track_path.parent().unwrap()).unwrap();
        std::fs::write(&track_path, serde_json::to_vec(&json!({
            "schema_version": 1, "kind": "translated", "lang": "en",
            "segments": [{"index": 1, "start_ms": 0, "end_ms": 1000, "text": "Hello there", "speaker": "S1"}],
        })).unwrap()).unwrap();
        store.query(
            "CREATE type::record('library_item', $item) CONTENT {
                 vv_id: $item, created_at_ms: 1, source_type: 'local_file', source_uri: string::slice($media, 1),
                 title: 'Voice setup fixture', media_path: string::slice($media, 1), duration_ms: 1000, width: 16,
                 height: 16, container: 'mkv', video_codec: 'h264', audio_codec: 'aac', thumbnail_path: NULL,
                 file_status: 'available', library_id: 'default'
             } RETURN NONE;
             CREATE type::record('subtitle_track', $track_key) CONTENT {
                 vv_id: $track, item_id: $item, kind: 'translated', lang: 'en', format: 'vv_json',
                 path: string::slice($track_path, 1), created_by: 'fixture', version: 1
             } RETURN NONE;",
            json!({
                "item": item_id, "track": track_id, "track_key": localization_record_key(&[&track_id]).unwrap(),
                "media": format!("~{}", media.to_string_lossy()), "track_path": format!("~{}", track_path.to_string_lossy()),
            }),
        ).unwrap();
        store.desktop_localization_speaker_upsert(item_id, "S1", DesktopSpeakerUpdate {
            render_mode: Some("standard_tts".into()), ..Default::default()
        }).unwrap();
        track_id
    }

    fn dub_request(item_id: &str, output_mode: &str) -> LocalizationRunRequest {
        serde_json::from_value(json!({
            "item_id": item_id, "asr_lang": null, "separation_backend": null, "output_mode": output_mode,
            "queue_export_pack": false, "queue_qc": true,
        })).unwrap()
    }

    fn run_row(store: &SurrealTrial, run_id: &str) -> Value {
        store.query("SELECT stage, state, error, <string> job_id AS job_id FROM ONLY type::record('trial_localization_run', $run);",
            json!({"run": run_id})).unwrap().remove(0)
    }

    fn active_run(store: &SurrealTrial, item_id: &str) -> Value {
        store.query("SELECT <string> run_id AS run_id FROM ONLY type::record('trial_localization_active_run', $item);",
            json!({"item": item_id})).unwrap().remove(0)
    }

    fn finish_job(store: &SurrealTrial, job_id: &str) {
        store.query("UPDATE type::record('job', $id) SET status = 'succeeded', progress = 1.0, finished_at_ms = 2 RETURN NONE;",
            json!({"id": job_id})).unwrap();
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0354_l4_a_run_without_its_voice_pack_installs_it_and_continues() {
        with_native_store(|store, paths, root| {
            store.prepare_trial_worker_queue().unwrap();
            store.prepare_desktop_localization_runs().unwrap();
            store.query(
                "UPSERT meta:surreal_desktop_dispatch_allowed SET key = 'surreal_desktop_dispatch_allowed', value = '1' RETURN NONE;
                 UPSERT meta:jobs_queue_paused SET key = 'jobs_queue_paused', value = '0' RETURN NONE;", json!({}),
            ).unwrap();

            // 1. The run reaches dubbing without the voice pack: it queues the install as its
            //    `voice_setup` stage, carrying the request to restart with.
            let track_a = ready_for_dub(store, paths, root, "l4-item-a");
            VOICE_BACKEND_INSTALLED_FOR_TEST.with(|installed| installed.set(Some(false)));
            let summary = store.desktop_start_localization_run(paths, dub_request("l4-item-a", "dub")).unwrap();
            assert_eq!(summary.stage, "voice_setup", "{:?}", summary.notes);
            assert_eq!(summary.translated_track_id.as_deref(), Some(track_a.as_str()));
            assert!(summary.notes.iter().any(|note| note.contains("Voice cloning needs a one-time setup")), "{:?}", summary.notes);
            let [install] = summary.queued_jobs.as_slice() else { panic!("one install job: {:?}", summary.queued_jobs) };
            assert_eq!(serde_json::to_value(&install.job_type).unwrap(), json!("install_phase2_packs_v1"));
            assert_eq!(install.item_id.as_deref(), Some("l4-item-a"));
            assert_eq!(install.batch_id.as_deref(), Some(summary.batch_id.as_str()));
            let params: Value = serde_json::from_str(&install.params_json).unwrap();
            assert_eq!(params["force"], false);
            assert_eq!(params["resume_localization_run"]["item_id"], "l4-item-a");
            assert_eq!(params["resume_localization_run"]["output_mode"], "dub");
            assert_eq!(params["resume_localization_run"]["queue_qc"], true);
            let run = run_row(store, &summary.batch_id);
            assert_eq!((run["stage"].as_str(), run["state"].as_str(), run["job_id"].as_str()),
                (Some("voice_setup"), Some("active"), Some(install.id.as_str())));
            // The install's own restart finds this run still active and starts no second one.
            let again = store.desktop_start_localization_run(paths, dub_request("l4-item-a", "dub")).unwrap();
            assert_eq!((again.batch_id.as_str(), again.stage.as_str()), (summary.batch_id.as_str(), "voice_setup"));
            assert!(again.notes.iter().any(|note| note.contains("already has an active")), "{:?}", again.notes);
            // Nothing moves while the install is queued.
            store.advance_desktop_localization_runs(paths).unwrap();
            assert_eq!(run_row(store, &summary.batch_id)["stage"].as_str(), Some("voice_setup"));

            // 2. The install finished and the pack is there: the same run continues with the dub.
            finish_job(store, &install.id);
            VOICE_BACKEND_INSTALLED_FOR_TEST.with(|installed| installed.set(Some(true)));
            store.advance_desktop_localization_runs(paths).unwrap();
            let run = run_row(store, &summary.batch_id);
            assert_eq!((run["stage"].as_str(), run["state"].as_str()), (Some("dub"), Some("active")), "{run}");
            assert_eq!(active_run(store, "l4-item-a")["run_id"].as_str(), Some(summary.batch_id.as_str()));
            let dub = store.desktop_jobs_by_exact_ids(std::iter::once(run["job_id"].as_str().unwrap())).unwrap().pop().unwrap();
            assert_eq!(serde_json::to_value(&dub.job_type).unwrap(), json!("dub_voice_preserving_v1"));
            assert_eq!(dub.batch_id.as_deref(), Some(summary.batch_id.as_str()));
            assert!(dub.params_json.contains(&track_a), "the dub renders the item's newest English subtitles");

            // 3. An install that finishes without the pack ends the run with the reason; it does
            //    not install again.
            ready_for_dub(store, paths, root, "l4-item-b");
            VOICE_BACKEND_INSTALLED_FOR_TEST.with(|installed| installed.set(Some(false)));
            let stuck = store.desktop_start_localization_run(paths, dub_request("l4-item-b", "dub")).unwrap();
            assert_eq!(stuck.stage, "voice_setup");
            finish_job(store, &stuck.queued_jobs[0].id);
            store.advance_desktop_localization_runs(paths).unwrap();
            let run = run_row(store, &stuck.batch_id);
            assert_eq!(run["state"].as_str(), Some("failed"), "{run}");
            assert!(run["error"].as_str().unwrap().contains("still not installed"), "{run}");
            assert!(active_run(store, "l4-item-b").is_null(), "the item is free for a new run");
            let installs = store.query(
                "SELECT VALUE count() FROM job WHERE type = 'install_phase2_packs_v1' AND item_id = 'l4-item-b' GROUP ALL;",
                json!({}),
            ).unwrap().remove(0);
            assert_eq!(installs, json!([1]));

            // 4. A subtitles-only run never asks for the voice pack.
            ready_for_dub(store, paths, root, "l4-item-c");
            let subtitles = store.desktop_start_localization_run(paths, dub_request("l4-item-c", "subtitles")).unwrap();
            assert_eq!(subtitles.stage, "subtitles");
            assert!(subtitles.queued_jobs.is_empty());
            VOICE_BACKEND_INSTALLED_FOR_TEST.with(|installed| installed.set(None));
        });
    }
}
