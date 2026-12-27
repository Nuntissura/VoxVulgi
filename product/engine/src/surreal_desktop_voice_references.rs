use std::{collections::BTreeSet, fs, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::jobs::{dub_render, JobRow};
use crate::paths::AppPaths;
use crate::surreal_desktop_asr::{attempt_binding, check_canceled, safe_item_directory_name};
use crate::surreal_desktop_localization::{
    identifier_binding, localization_media_input, localization_owned_directory, localization_record_key,
};
use crate::surreal_desktop_localization_run::{enqueue_localization_stage, LocalizationStageContext};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::voice_reference_candidates::{
    generate_isolated_reference_bundle, VoiceReferenceCandidateBundle, VoiceReferenceSource,
};
use crate::{speakers, subtitle_tracks, EngineError, Result};

pub(crate) const VOICE_REFERENCE_JOB_KIND: &str = "generate_source_voice_references_v1";

const ENQUEUE: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = SELECT * FROM ONLY type::record('library_item', $item_id);
LET $track = SELECT * FROM ONLY type::record('subtitle_track', $track_key);
IF $item = NONE OR $item = NULL OR $item.media_path != string::slice($media_path, 1)
    OR $track.item_id != $item_id OR $track.version != $track_version
    OR $track.path != string::slice($track_path, 1) {
    THROW 'Voice-reference source changed before queue admission';
};
CREATE type::record('job', $id) CONTENT {
    vv_id: $id, item_id: $item_id, batch_id: $native_localization_batch,
    type: $job_type, track: 'localization', lane: 'single', status: 'queued',
    progress: 0.0, attempt_no: 1, created_at_ms: $now, app_busy_attempts: 0,
    params_json: string::slice($params, 1), target_title: $item.title,
    logs_path: string::slice($logs_path, 1)
} RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
COMMIT TRANSACTION;
"#;

const SPEAKER_SNAPSHOTS: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT speaker_key, updated_at_ms, render_mode, tts_voice_profile_path, tts_voice_profile_paths_json
    FROM item_speaker WHERE item_id = $item_id;
"#;

const PUBLISH: &str = r#"
BEGIN TRANSACTION;
LET $job = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
IF $job.status = 'running' AND $job.type = $job_type AND $job.attempt_no = $attempt
    AND $job.trial_claim_nonce = $claim_nonce AND $ticket.job_id = $id AND $ticket.attempt_no = $attempt {
    LET $item_id = $job.item_id;
    LET $source = SELECT VALUE media_path FROM ONLY type::record('library_item', $item_id)
        WHERE media_path=string::slice($media_path, 1) AND (file_status ?? 'available')='available';
    LET $track = SELECT VALUE vv_id FROM ONLY type::record('subtitle_track', $track_key)
        WHERE item_id=$item_id AND path=string::slice($track_path, 1) AND version=$track_version;
    IF $source = NONE OR $source = NULL OR $track = NONE OR $track = NULL {
        UPDATE $job SET status='failed', error='Voice-reference source changed before publication',
            finished_at_ms=$now, trial_claim_nonce=NONE RETURN NONE;
    } ELSE {
        LET $eligible = SELECT * FROM $candidates WHERE
            IF existed {
                type::record('item_speaker', key).speaker_key = string::slice(speaker, 1)
                AND (type::record('item_speaker', key).updated_at_ms ?? -1) = (revision ?? -1)
                AND (type::record('item_speaker', key).render_mode ?? '') = string::slice(expected_mode, 1)
                AND (type::record('item_speaker', key).tts_voice_profile_path ?? '') = string::slice(expected_path, 1)
                AND (type::record('item_speaker', key).tts_voice_profile_paths_json ?? '') = string::slice(expected_paths, 1)
            } ELSE {
                type::record('item_speaker', key).speaker_key = NONE
            };
        FOR $candidate IN $eligible {
            LET $record = type::record('item_speaker', $candidate.key);
            UPSERT $record SET item_id=$item_id, speaker_key=string::slice($candidate.speaker, 1),
                tts_voice_profile_path=string::slice($candidate.path, 1),
                tts_voice_profile_paths_json=string::slice($candidate.paths_json, 1),
                created_at_ms=($record.created_at_ms ?? $now), updated_at_ms=$now RETURN NONE;
        };
        LET $applied = $eligible.map(|$candidate| string::slice($candidate.speaker, 1));
        LET $outcome = IF array::len($applied) = 0 { 'no_samples_applied' } ELSE { 'samples_applied' };
        UPDATE $job SET status='succeeded', error=NULL, progress=1.0,
            finished_at_ms=$now, trial_claim_nonce=NONE, native_localization_track_id=$track,
            native_source_voice_references=object::extend($vv_voice_report($report), { outcome:$outcome, applied_speakers:$applied })
            RETURN NONE;
    };
};
COMMIT TRANSACTION;
"#;

#[derive(Serialize, Deserialize)]
struct VoiceReferenceParams {
    item_id: String,
    source_track_id: String,
    speaker_keys: BTreeSet<String>,
}

#[derive(Deserialize)]
struct SpeakerSnapshot {
    speaker_key: String,
    updated_at_ms: Option<i64>,
    render_mode: Option<String>,
    tts_voice_profile_path: Option<String>,
    tts_voice_profile_paths_json: Option<String>,
}

impl SpeakerSnapshot {
    fn needs_reference(&self) -> bool {
        self.render_mode.as_deref() != Some("standard_tts")
            && speakers::decode_profile_paths(
                self.tts_voice_profile_paths_json.clone(), self.tts_voice_profile_path.clone(),
            ).is_empty()
    }
}

#[derive(Serialize)]
struct ReferenceAttachment {
    key: String,
    speaker: String,
    path: String,
    paths_json: String,
    existed: bool,
    revision: Option<i64>,
    expected_mode: String,
    expected_path: String,
    expected_paths: String,
}

#[derive(Serialize)]
struct ReferenceReport {
    bundles: Vec<VoiceReferenceCandidateBundle>,
    unavailable_speakers: Vec<String>,
    errors: Vec<ReferenceFailure>,
}

#[derive(Serialize)]
struct ReferenceFailure {
    speaker_key: String,
    error: String,
}

pub(crate) struct DesktopVoiceReferencePublication {
    media_path: String,
    track: subtitle_tracks::SubtitleTrackRow,
    candidates: Vec<ReferenceAttachment>,
    report: ReferenceReport,
}

impl SurrealTrial {
    pub(crate) fn desktop_enqueue_source_voice_references(
        &self, paths: &AppPaths, item_id: String, track_id: String, speaker_keys: Vec<String>,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        let media_path = self.desktop_localization_media_path(item_id)?;
        localization_media_input(paths, &media_path)?;
        let track = self.exact_voice_reference_track(item_id, &track_id)?;
        dub_render::owned_file(paths, Path::new(&track.path)).map_err(|error| error.to_string())?;
        let speaker_keys = speaker_keys.into_iter().filter_map(|speaker| {
            let key = speaker.trim();
            (!key.is_empty()).then(|| key.to_owned())
        }).collect::<BTreeSet<_>>();
        if speaker_keys.is_empty() {
            return Err("Choose at least one speaker missing a voice reference".into());
        }
        let id = Uuid::new_v4().to_string();
        let params = VoiceReferenceParams { item_id:item_id.into(), source_track_id:track_id, speaker_keys };
        let params = serde_json::to_string(&params).map_err(|error| error.to_string())?;
        let mut vars = identifier_binding(item_id);
        vars["id"] = json!(id);
        vars["job_type"] = json!(VOICE_REFERENCE_JOB_KIND);
        vars["now"] = json!(now_ms());
        vars["media_path"] = json!(format!("~{media_path}"));
        vars["track_key"] = json!(localization_record_key(&[&track.id])?);
        vars["track_path"] = json!(format!("~{}", track.path));
        vars["track_version"] = json!(track.version);
        vars["params"] = json!(format!("~{params}"));
        vars["logs_path"] = json!(format!("~logs/jobs/{id}.jsonl"));
        enqueue_localization_stage(self, ENQUEUE, vars, &id, item_id, "voice_references", context)?;
        self.desktop_jobs_by_exact_ids(std::iter::once(id.as_str()))?.pop()
            .ok_or_else(|| "Voice-reference job could not be read back after queue admission".into())
    }

    fn exact_voice_reference_track(
        &self, item_id: &str, track_id: &str,
    ) -> std::result::Result<subtitle_tracks::SubtitleTrackRow, String> {
        self.desktop_localization_track(track_id)?.filter(|track| track.item_id == item_id)
            .ok_or_else(|| "The selected voice-reference track does not belong to this item".into())
    }

    pub(crate) fn prepare_desktop_voice_references(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &impl Fn() -> bool,
    ) -> Result<DesktopVoiceReferencePublication> {
        let params: VoiceReferenceParams = serde_json::from_value(work.params.clone())?;
        let item_id = safe_item_directory_name(&params.item_id)?;
        let track = self.exact_voice_reference_track(item_id, &params.source_track_id)
            .map_err(EngineError::InstallFailed)?;
        let track_path = dub_render::owned_file(paths, Path::new(&track.path))?;
        let document = subtitle_tracks::load_document_from_path(&track_path)?;
        let media_path = self.desktop_localization_media_path(item_id).map_err(EngineError::InstallFailed)?;
        let media = localization_media_input(paths, &media_path).map_err(EngineError::InstallFailed)?;
        dub_render::runtime_file(paths, &paths.ffmpeg_bin_path())?;
        let snapshots: Vec<SpeakerSnapshot> = self.localization_query(SPEAKER_SNAPSHOTS, identifier_binding(item_id))
            .map_err(EngineError::InstallFailed)?;
        let source = VoiceReferenceSource { item_id, track_id:&track.id, media_path:&media, segments:&document.segments };
        let parent = localization_owned_directory(paths, &["derived", "items", item_id, "voice", "reference_candidates"])
            .map_err(EngineError::InstallFailed)?;
        let directory = parent.join(Uuid::new_v4().to_string());
        fs::create_dir(&directory)?;
        let mut candidates = Vec::new();
        let mut report = ReferenceReport { bundles:Vec::new(), unavailable_speakers:Vec::new(), errors:Vec::new() };
        self.desktop_localization_job_progress(work, 0.12)?;
        for speaker in params.speaker_keys {
            check_canceled(canceled)?;
            let snapshot = snapshots.iter().find(|entry| entry.speaker_key == speaker);
            if snapshot.is_some_and(|snapshot| !snapshot.needs_reference()) {
                continue;
            }
            let result = generate_isolated_reference_bundle(paths, &source, &speaker, &directory, canceled);
            check_canceled(canceled)?;
            let bundle = match result {
                Ok(Some(bundle)) => bundle,
                Ok(None) => {
                    report.unavailable_speakers.push(speaker);
                    continue;
                }
                Err(error) => {
                    report.errors.push(ReferenceFailure { speaker_key:speaker, error:error.to_string() });
                    continue;
                }
            };
            let path = dub_render::owned_file(paths, Path::new(&bundle.candidate_path))?;
            if !bundle.candidate_exists || fs::metadata(path)?.len() <= 44 {
                report.unavailable_speakers.push(speaker);
                continue;
            }
            let paths_json = serde_json::to_string(&[&bundle.candidate_path])?;
            candidates.push(ReferenceAttachment {
                key:localization_record_key(&[item_id, &speaker]).map_err(EngineError::InstallFailed)?,
                speaker:format!("~{speaker}"), path:format!("~{}", bundle.candidate_path),
                paths_json:format!("~{paths_json}"), existed:snapshot.is_some(),
                revision:snapshot.and_then(|entry| entry.updated_at_ms),
                expected_mode:format!("~{}", snapshot.and_then(|entry| entry.render_mode.as_deref()).unwrap_or_default()),
                expected_path:format!("~{}", snapshot.and_then(|entry| entry.tts_voice_profile_path.as_deref()).unwrap_or_default()),
                expected_paths:format!("~{}", snapshot.and_then(|entry| entry.tts_voice_profile_paths_json.as_deref()).unwrap_or_default()),
            });
            report.bundles.push(bundle);
        }
        Ok(DesktopVoiceReferencePublication { media_path, track, candidates, report })
    }

    pub(crate) fn finish_desktop_voice_references(
        &self, work: &TrialWork, publication: &DesktopVoiceReferencePublication,
    ) -> std::result::Result<(), String> {
        let mut vars = attempt_binding(work);
        vars["job_type"] = json!(VOICE_REFERENCE_JOB_KIND);
        vars["now"] = json!(now_ms());
        vars["media_path"] = json!(format!("~{}", publication.media_path));
        vars["track_key"] = json!(localization_record_key(&[&publication.track.id])?);
        vars["track_path"] = json!(format!("~{}", publication.track.path));
        vars["track_version"] = json!(publication.track.version);
        vars["candidates"] = json!(&publication.candidates);
        // WP-0372 (VV-0372-TD-011): the report's text travels guarded; `$vv_voice_report` strips it.
        vars["report"] = json!(&publication.report);
        crate::surreal_store_text::guard_voice_report(&mut vars["report"]);
        let _writer = self.lock_trial_work()?;
        self.query(&crate::surreal_store_text::with_text(PUBLISH), vars)?;
        Ok(())
    }
}
