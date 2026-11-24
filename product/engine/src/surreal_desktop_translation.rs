use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use uuid::Uuid;

use crate::jobs::{empty_transcript_error_message, JobRow, TranslateLocalParams};
use crate::paths::AppPaths;
use crate::subtitle_tracks::{self, SubtitleTrackRow};
use crate::surreal_desktop_asr::{
    attempt_binding, check_canceled, isolated_asr_model_id, safe_item_directory_name,
    verified_asr_model,
};
use crate::surreal_desktop_localization::{
    identifier_binding, localization_media_input, localization_owned_directory, localization_profile_file,
    localization_runtime_file,
    localization_record_key, write_subtitle_artifacts,
};
use crate::surreal_desktop_localization_run::{enqueue_localization_stage, LocalizationStageContext};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::translate::{self, GlossaryBundle, TranslateOptions, TranslationStyleSettings};
use crate::{ffmpeg, persistence, subtitles, EngineError, Result};

pub(crate) const TRANSLATION_JOB_KIND: &str = "translate_local";

const ENQUEUE_TRANSLATION: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = SELECT title FROM ONLY type::record('library_item', $item_id)
    WHERE media_path=string::slice($media_path, 1) AND (file_status ?? 'available')='available';
LET $source = SELECT VALUE vv_id FROM ONLY type::record('subtitle_track', $source_key)
    WHERE item_id=$item_id AND path=string::slice($source_path, 1);
IF $item = NONE OR $item = NULL OR $source = NONE OR $source = NULL {
    THROW 'Translation media or subtitle track changed before queue admission';
};
CREATE type::record('job', $id) CONTENT {
    vv_id:$id, item_id:$item_id, type:'translate_local', track:'localization', lane:'single',
    status:'queued', progress:0.0, attempt_no:1, created_at_ms:$now, app_busy_attempts:0,
    params_json:string::slice($params, 1), target_title:$item.title,
    logs_path:string::slice($logs_path, 1), batch_id:$native_localization_batch
} RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
COMMIT TRANSACTION;
"#;

const PUBLISH_TRANSLATION: &str = r#"
BEGIN TRANSACTION;
LET $job = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
IF $job.status='running' AND $job.type='translate_local' AND $job.attempt_no=$attempt
    AND $job.trial_claim_nonce=$claim_nonce AND $ticket.attempt_no=$attempt {
    LET $item_id = $job.item_id;
    LET $item = SELECT VALUE vv_id FROM ONLY type::record('library_item', $item_id)
        WHERE media_path=string::slice($media_path, 1) AND (file_status ?? 'available')='available';
    LET $source = SELECT VALUE vv_id FROM ONLY type::record('subtitle_track', $source_key)
        WHERE item_id=$item_id AND path=string::slice($source_path, 1);
    IF $item = NONE OR $item = NULL OR $source = NONE OR $source = NULL {
        UPDATE $job SET status='failed', error='Translation media or subtitle track changed before publication',
            finished_at_ms=$now, trial_claim_nonce=NULL RETURN NONE;
    } ELSE {
        LET $versions = SELECT VALUE version FROM subtitle_track WHERE item_id=$item_id
            AND kind='translated' AND lang='en' AND format='ytfetch_subtitle_json_v1'
            ORDER BY version DESC LIMIT 1;
        CREATE type::record('subtitle_track', $track_key) CONTENT {
            vv_id:$track_id, item_id:$item_id, kind:'translated', lang:'en',
            format:'ytfetch_subtitle_json_v1', path:string::slice($path, 1),
            created_by:string::slice($created_by, 1), version:($versions[0] ?? 0) + 1
        } RETURN NONE;
        UPDATE $job SET status='succeeded', progress=1.0, error=NULL, finished_at_ms=$now,
            native_localization_track_id=$track_id,
            trial_claim_nonce=NULL RETURN NONE;
    };
};
COMMIT TRANSACTION;
"#;

pub(crate) struct DesktopTranslationPublication {
    track_id: String,
    path: PathBuf,
    media_path: String,
    source_track: SubtitleTrackRow,
    model_id: String,
}

impl SurrealTrial {
    pub fn desktop_enqueue_translation(
        &self,
        paths: &AppPaths,
        item_id: String,
        source_track_id: String,
    ) -> std::result::Result<JobRow, String> {
        self.desktop_enqueue_translation_stage(paths, item_id, source_track_id, None)
    }

    pub(crate) fn desktop_enqueue_translation_stage(
        &self, paths: &AppPaths, item_id: String, source_track_id: String,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        let media_path = self.desktop_localization_media_path(item_id)?;
        localization_media_input(paths, &media_path)?;
        let source_track = self.desktop_translation_source_track(item_id, source_track_id.trim())?;
        localization_profile_file(paths, &source_track.path)?;
        let glossary = self.desktop_translation_glossary_get(paths, Some(item_id))?;
        let style = self.desktop_translation_style_get(paths, item_id)?.unwrap_or_default();
        let params = TranslateLocalParams::standalone(
            item_id.to_owned(), source_track.id.clone(), isolated_asr_model_id(paths)?,
            glossary.effective_entries, style,
        );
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
        enqueue_localization_stage(self, ENQUEUE_TRANSLATION, binding, &id, item_id, "translate", context)?;
        let jobs = self.desktop_jobs_by_exact_ids(std::iter::once(id.as_str()))?;
        let [job]: [JobRow; 1] = jobs.try_into()
            .map_err(|_| "Translation job could not be read back after enqueue")?;
        Ok(job)
    }

    pub fn desktop_translation_style_get(
        &self,
        paths: &AppPaths,
        item_id: &str,
    ) -> std::result::Result<Option<TranslationStyleSettings>, String> {
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        localization_owned_directory(paths, &["derived", "items", item_id])?;
        checked_optional_file(paths, &paths.item_translation_style_path(item_id))?;
        translate::translation_style_load(paths, item_id).map_err(|error| error.to_string())
    }

    pub fn desktop_translation_style_set(
        &self,
        paths: &AppPaths,
        item_id: &str,
        settings: TranslationStyleSettings,
    ) -> std::result::Result<TranslationStyleSettings, String> {
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        localization_owned_directory(paths, &["derived", "items", item_id])?;
        checked_optional_file(paths, &paths.item_translation_style_path(item_id))?;
        translate::translation_style_save(paths, item_id, settings).map_err(|error| error.to_string())
    }

    pub fn desktop_translation_glossary_get(
        &self,
        paths: &AppPaths,
        item_id: Option<&str>,
    ) -> std::result::Result<GlossaryBundle, String> {
        localization_owned_directory(paths, &["config"])?;
        checked_optional_file(paths, &paths.glossary_path())?;
        if let Some(item_id) = item_id {
            let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
            localization_owned_directory(paths, &["derived", "items", item_id])?;
            checked_optional_file(paths, &paths.item_glossary_path(item_id))?;
        }
        translate::glossary_bundle(paths, item_id).map_err(|error| error.to_string())
    }

    fn desktop_translation_source_track(
        &self,
        item_id: &str,
        track_id: &str,
    ) -> std::result::Result<SubtitleTrackRow, String> {
        self.desktop_localization_track(track_id)?
            .filter(|track| track.item_id == item_id)
            .ok_or_else(|| "The selected subtitle track does not belong to this item".into())
    }

    pub(crate) fn prepare_desktop_translation(
        &self,
        work: &TrialWork,
        paths: &AppPaths,
        canceled: &impl Fn() -> bool,
    ) -> Result<DesktopTranslationPublication> {
        let params: TranslateLocalParams = serde_json::from_value(work.params.clone())?;
        if work.kind != TRANSLATION_JOB_KIND || !params.is_standalone() {
            return Err(EngineError::InstallFailed("This translation job requires a localization continuation".into()));
        }
        let style = params.translation_style.ok_or_else(|| {
            EngineError::InstallFailed("Translation job has no translation-style snapshot".into())
        })?;
        check_canceled(canceled)?;
        let item_id = safe_item_directory_name(&params.item_id)?;
        let media_path = self.desktop_localization_media_path(item_id).map_err(EngineError::InstallFailed)?;
        let input = localization_media_input(paths, &media_path).map_err(EngineError::InstallFailed)?;
        let source_track = self.desktop_translation_source_track(item_id, &params.source_track_id)
            .map_err(EngineError::InstallFailed)?;
        let source_path = localization_profile_file(paths, &source_track.path).map_err(EngineError::InstallFailed)?;
        let source = subtitle_tracks::load_document_from_path(&source_path)?;
        if subtitles::usable_segment_count(&source) == 0 {
            return Err(EngineError::InstallFailed(empty_transcript_error_message(
                "Translation source track", source.segments.len(), 0, &media_path,
            )));
        }
        let ffmpeg_path = localization_runtime_file(paths, &paths.ffmpeg_bin_path().to_string_lossy())
            .map_err(|error| EngineError::InstallFailed(format!("Bundled FFmpeg is unavailable: {error}")))?;
        let model = verified_asr_model(paths, &params.model_id)?;
        check_canceled(canceled)?;

        let track_id = Uuid::new_v4().to_string();
        let parent = localization_owned_directory(paths, &["derived", "items", item_id, "translate"])
            .map_err(EngineError::InstallFailed)?;
        let directory = parent.join(&track_id);
        fs::create_dir(&directory)?;
        let audio = directory.join("audio_16k.wav");
        let translated = (|| {
            ffmpeg::extract_isolated_audio_wav_16k_mono(&ffmpeg_path, &input, &audio, canceled)?;
            check_canceled(canceled)?;
            self.desktop_localization_job_progress(work, 0.25)?;
            translate::translate_doc_with_verified_whisper_model(
                &source, &audio, &params.model_id, &model, &paths.glossary_path(),
                TranslateOptions {
                    glossary_entries: params.glossary_entries,
                    translation_style: Some(style),
                    ..TranslateOptions::default()
                },
            )
        })();
        let _ = fs::remove_file(&audio);
        check_canceled(canceled)?;
        let translated = translated?;
        let report = &translated.report;
        if report.aligned_usable_segment_count == 0 {
            let reason = if report.translated_raw_segment_count == 0 {
                "no_translation_segments_returned"
            } else if report.translated_usable_segment_count == 0 {
                "all_translation_segments_empty_after_filtering"
            } else {
                "translated_segments_did_not_align_to_source_windows"
            };
            return Err(EngineError::InstallFailed(format!(
                "Translation produced no usable English subtitle segments ({reason}; whisper raw segments: {}; whisper usable segments: {}; aligned usable segments: 0; media: {media_path}). No downstream localization stages were queued.",
                report.translated_raw_segment_count, report.translated_usable_segment_count,
            )));
        }
        self.desktop_localization_job_progress(work, 0.85)?;
        let artifacts = ["json", "srt", "vtt"].map(|extension| directory.join(format!("en.{extension}")));
        write_subtitle_artifacts(&artifacts, subtitles::render_artifacts(&translated.doc)?)
            .map_err(EngineError::InstallFailed)?;
        let job_id = safe_item_directory_name(&work.id)?;
        let report_directory = localization_owned_directory(paths, &["derived", "jobs", job_id])
            .map_err(EngineError::InstallFailed)?;
        let report_path = report_directory.join("translate_report.json");
        checked_optional_file(paths, &report_path).map_err(EngineError::InstallFailed)?;
        persistence::atomic_write_text(&report_path, &format!("{}\n", serde_json::to_string_pretty(report)?))?;
        check_canceled(canceled)?;
        let [path, _, _] = artifacts;
        Ok(DesktopTranslationPublication {
            track_id, path, media_path, source_track, model_id: params.model_id,
        })
    }

    pub(crate) fn finish_desktop_translation(
        &self,
        work: &TrialWork,
        publication: &DesktopTranslationPublication,
    ) -> std::result::Result<(), String> {
        let mut binding = attempt_binding(work);
        binding["now"] = json!(now_ms());
        binding["track_id"] = json!(&publication.track_id);
        binding["track_key"] = json!(localization_record_key(&[&publication.track_id])?);
        binding["path"] = json!(format!("~{}", publication.path.to_string_lossy()));
        binding["media_path"] = json!(format!("~{}", publication.media_path));
        binding["source_key"] = json!(localization_record_key(&[&publication.source_track.id])?);
        binding["source_path"] = json!(format!("~{}", publication.source_track.path));
        binding["created_by"] = json!(format!("~translate:whispercpp:{}", publication.model_id));
        let _writer = self.lock_trial_work()?;
        self.query(PUBLISH_TRANSLATION, binding)?;
        Ok(())
    }
}

fn checked_optional_file(paths: &AppPaths, path: &Path) -> std::result::Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => localization_profile_file(paths, &path.to_string_lossy()).map(|_| ()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
