use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::jobs::{self, ImportLocalParams, JobRow};
use crate::{config, library};
use crate::localization_workspace_query::WorkspacePage;
use crate::paths::{AppPaths, RuntimeMode};
use crate::speakers::{self, ItemSpeakerSetting};
use crate::subtitle_tracks::{self, SubtitleTrackRow};
use crate::subtitles::{self, SubtitleDocument};
use crate::surreal_desktop_dub::{DesktopDubExportOutput, DesktopDubMixOutput};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::voice_library::{self, VoiceLibraryProfile, VoiceLibraryProfileDetail, VoiceLibraryReference};
use crate::voice_plans::{self, ItemVoicePlan, ItemVoicePlanUpsert};

const WORKSPACE_PAGE: &str = r#"
LET $read_page = |$bounds| {
    LET $workspace = SELECT item_id, selected_at_ms FROM localization_workspace_item;
    LET $members = $workspace.map(|$member| {
        LET $item = SELECT * FROM ONLY type::record('library_item', $member.item_id);
        RETURN { item: $item, selected_at_ms: $member.selected_at_ms,
            item_created_at_ms: $item.created_at_ms, item_id: $item.vv_id };
    }).filter(|$member| $member.item != NONE AND $member.item != NULL);
    LET $page = SELECT * FROM $members
        ORDER BY selected_at_ms DESC, item_created_at_ms DESC, item_id DESC
        LIMIT $bounds.limit START $bounds.offset;
    LET $items = SELECT item.vv_id AS id, item.created_at_ms AS created_at_ms,
        item.source_type AS source_type, item.source_uri AS source_uri, item.title AS title,
        item.media_path AS media_path, item.duration_ms AS duration_ms, item.width AS width,
        item.height AS height, item.container AS container, item.video_codec AS video_codec,
        item.audio_codec AS audio_codec, item.thumbnail_path AS thumbnail_path
        FROM $page;
    RETURN { items: $items, total: array::len($members) };
};
RETURN $read_page({ limit: $limit, offset: $offset });
"#;

static LOCAL_IMPORT_PREPARATION: Mutex<()> = Mutex::new(());

const LOCAL_IMPORT_MATCH: &str = r#"
LET $paths = $bound.map(|$path| string::slice($path, 1));
SELECT vv_id AS id, media_path, created_at_ms
    FROM library_item WHERE media_path.?.lowercase() IN $paths
    ORDER BY created_at_ms DESC, id DESC;
"#;

const LOCAL_IMPORT_PENDING: &str = r#"
SELECT vv_id AS id, params_json, created_at_ms FROM job
    WHERE type = 'import_local' AND status IN ['queued','running']
    ORDER BY created_at_ms ASC, id ASC;
"#;

const PUBLISH_LOCAL_IMPORT: &str = r#"
BEGIN TRANSACTION;
IF $new_item != NULL {
    LET $decoded = object::from_entries(object::entries($new_item).map(|$field| [
        $field[0], IF type::is_string($field[1]) {
            IF string::starts_with($field[1], '~') { string::slice($field[1], 1) } ELSE { $field[1] }
        } ELSE { $field[1] }
    ]));
    LET $default_library = (SELECT VALUE vv_id FROM video_library WHERE kind='default' LIMIT 1)[0];
    CREATE type::record('library_item', $item_id) CONTENT object::extend($decoded, {
        library_id: $default_library, origin: 'local_import', file_status: 'available'
    }) RETURN NONE;
};
LET $item = SELECT vv_id, title, media_path FROM ONLY type::record('library_item', $item_id);
IF $item = NONE OR $item = NULL { THROW 'Local import could not resolve its exact library item'; };
IF $workspace {
    UPSERT type::record('localization_workspace_item', $workspace_key)
        SET item_id=$item_id, selected_at_ms=$now,
            selection_source=IF $new_item = NULL { 'localization_import_reuse' } ELSE { 'localization_import' },
            selection_path=$item.media_path RETURN NONE;
};
CREATE type::record('job', $job_id) CONTENT object::extend($job, {
    item_id:$item_id, target_title:$item.title, params_json:string::slice($params_json, 1)
}) RETURN NONE;
COMMIT TRANSACTION;
"#;

const IMPORT_FOLLOW_UP_WARNING: &str = r#"
UPDATE type::record('job', $id) SET native_localization_continuation = { state:'failed', reason:string::slice($reason, 1) }
    WHERE type = 'import_local' AND status = 'succeeded' RETURN NONE;
"#;

const TRACKS: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT vv_id AS id, item_id, kind, lang, format, path, created_by, version
    FROM subtitle_track WHERE item_id = $id
    ORDER BY kind ASC, lang ASC, version DESC;
"#;

const TRACK_BY_ID: &str = r#"
SELECT vv_id AS id, item_id, kind, lang, format, path, created_by, version
    FROM ONLY type::record('subtitle_track', $key);
"#;

const NEXT_TRACK_VERSION: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE version FROM subtitle_track WHERE item_id = $id
    AND kind = string::slice($kind, 1) AND lang = string::slice($lang, 1)
    AND format = string::slice($format, 1) ORDER BY version DESC LIMIT 1;
"#;

const PUBLISH_TRACK_VERSION: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $kind = string::slice($kind, 1);
LET $lang = string::slice($lang, 1);
LET $format = string::slice($format, 1);
LET $item = SELECT VALUE vv_id FROM ONLY type::record('library_item', $item_id);
LET $base = SELECT VALUE vv_id FROM ONLY type::record('subtitle_track', $base_key);
IF $item = NONE OR $item = NULL OR $base = NONE OR $base = NULL {
    THROW 'Subtitle track or its library item no longer exists';
};
LET $versions = SELECT VALUE version FROM subtitle_track WHERE item_id = $item_id
    AND kind = $kind AND lang = $lang AND format = $format AND version >= $version LIMIT 1;
IF array::len($versions) > 0 { THROW 'Subtitle version already exists'; };
CREATE type::record('subtitle_track', $key) CONTENT {
    vv_id: $track_id, item_id: $item_id, kind: $kind, lang: $lang, format: $format,
    path: string::slice($path, 1), created_by: 'user', version: $version
} RETURN NONE;
COMMIT TRANSACTION;
"#;

const SPEAKERS: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT item_id, speaker_key, display_name, voice_profile_id, tts_voice_id,
    tts_voice_profile_path, tts_voice_profile_paths_json, style_preset, prosody_preset,
    pronunciation_overrides, render_mode, subtitle_prosody_mode, created_at_ms, updated_at_ms
    FROM item_speaker WHERE item_id = $id ORDER BY speaker_key ASC;
"#;

const VOICE_PLAN: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT item_id, goal, preferred_backend_id, fallback_backend_id, selected_candidate_id,
    selected_variant_label, notes, created_at_ms, updated_at_ms
    FROM item_voice_plan WHERE item_id = $id LIMIT 1;
"#;

// The items' jobs are read once through the job item index. Read per item inside the map, the
// same condition scans the whole job table for every item.
const HOME_ROWS: &str = r#"
LET $ids = $items.map(|$input| IF $input.uuid_reference { $input.bound } ELSE { string::slice($input.bound, 1) });
LET $item_jobs = SELECT vv_id AS id, item_id, batch_id, type AS job_type,
    IF status IN ['queued','running','succeeded','canceled'] { status } ELSE { 'failed' } AS status,
    progress, error, created_at_ms, started_at_ms, finished_at_ms, logs_path, params_json,
    target_title, retry_of_job_id, retry_replacement_job_id, native_localization_continuation,
    track ?? 'unclassified' AS track, attempt_no ?? 1 AS attempt_no, dub_artifact
    FROM job WHERE item_id IN $ids;
RETURN $items.map(|$input| {
    LET $id = IF $input.uuid_reference { $input.bound } ELSE { string::slice($input.bound, 1) };
    LET $source = SELECT VALUE media_path FROM ONLY type::record('library_item', $id);
    LET $tracks = SELECT vv_id AS id, item_id, kind, lang, format, path, created_by, version
        FROM subtitle_track WHERE item_id = $id ORDER BY kind ASC, lang ASC, version DESC;
    LET $own = SELECT * FROM $item_jobs WHERE item_id = $id;
    LET $jobs = SELECT * OMIT dub_artifact FROM $own ORDER BY created_at_ms DESC LIMIT 80;
    LET $active = (SELECT generation_id, source_job_id FROM localization_preview_active
        WHERE item_id = $id AND variant_key = '' LIMIT 1)[0];
    LET $publication = IF $active != NONE AND $active != NULL {
        (SELECT generation_id, artifact_path, artifact_bytes, artifact_sha256, phase
            FROM localization_preview_publication
            WHERE item_id = $id AND variant_key = '' AND generation_id = $active.generation_id
                AND source_job_id = $active.source_job_id LIMIT 1)[0]
    } ELSE { NONE };
    LET $native_mix = (SELECT VALUE {
        path: dub_artifact.path, bytes: dub_artifact.bytes,
        used_source_audio_fallback: dub_artifact.used_source_audio_fallback
    } FROM $own WHERE job_type = 'mix_dub_preview_v1' AND status = 'succeeded'
        AND dub_artifact.kind = 'mix' AND dub_artifact.variant_key = ''
        ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 1)[0];
    LET $native_export = (SELECT VALUE {path: dub_artifact.path, bytes: dub_artifact.bytes}
        FROM $own WHERE job_type = 'export_pack_v1' AND status = 'succeeded'
            AND dub_artifact.kind = 'export_pack' AND dub_artifact.variant_key = ''
        ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 1)[0];
    RETURN { item_id: $id, source_media_path: $source, tracks: $tracks,
        recent_jobs: $jobs, active: $active != NONE AND $active != NULL, publication: $publication,
        continuation: $jobs[0].native_localization_continuation, native_mix: $native_mix,
        native_export: $native_export };
});
"#;

const VOICE_COLUMNS: &str = "vv_id AS id, kind, name, description, display_name, tts_voice_id, tts_voice_profile_path, tts_voice_profile_paths_json, style_preset, prosody_preset, pronunciation_overrides, render_mode, subtitle_prosody_mode, created_at_ms, updated_at_ms, '' AS dir_path";

#[derive(Deserialize)]
struct StoredSpeaker {
    #[serde(flatten)]
    settings: ItemSpeakerSetting,
    tts_voice_profile_paths_json: Option<String>,
}

impl StoredSpeaker {
    fn into_settings(self) -> ItemSpeakerSetting {
        let mut settings = self.settings;
        settings.tts_voice_profile_paths = speakers::decode_profile_paths(
            self.tts_voice_profile_paths_json,
            settings.tts_voice_profile_path.clone(),
        );
        settings
    }
}

#[derive(Deserialize)]
struct StoredVoiceProfile {
    #[serde(flatten)]
    profile: VoiceLibraryProfile,
    tts_voice_profile_paths_json: Option<String>,
}

impl StoredVoiceProfile {
    fn into_profile(self, paths: &AppPaths) -> VoiceLibraryProfile {
        let mut profile = self.profile;
        profile.dir_path = paths.voice_library_profile_dir(&profile.id).to_string_lossy().into_owned();
        profile.tts_voice_profile_paths = voice_library::decode_profile_paths(
            self.tts_voice_profile_paths_json,
            profile.tts_voice_profile_path.clone(),
        );
        profile
    }
}

#[derive(Deserialize)]
struct StoredVoiceDetail {
    profile: Option<StoredVoiceProfile>,
    references: Vec<VoiceLibraryReference>,
}

pub struct DesktopLocalizationHomeRow {
    pub item_id: String,
    pub source_media_path: Option<String>,
    pub tracks: Vec<SubtitleTrackRow>,
    pub recent_jobs: Vec<JobRow>,
    pub preview: DesktopLocalizationPreview,
    pub continuation: Option<DesktopLocalizationContinuation>,
    pub native_mix: Option<DesktopDubMixOutput>,
    pub native_export: Option<DesktopDubExportOutput>,
}

#[derive(Deserialize)]
pub struct DesktopLocalizationContinuation {
    pub state: String,
    pub reason: String,
}

pub enum DesktopLocalizationPreview {
    CanonicalAbsence,
    LineageFailure(String),
    Committed {
        generation_id: String,
        artifact_path: String,
        artifact_bytes: u64,
        artifact_sha256: String,
    },
}

#[derive(Debug, Default, Deserialize)]
pub struct DesktopSpeakerUpdate {
    pub display_name: Option<String>,
    pub voice_profile_id: Option<String>,
    pub tts_voice_id: Option<String>,
    pub tts_voice_profile_path: Option<String>,
    pub tts_voice_profile_paths: Option<Vec<String>>,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
}

#[derive(Deserialize)]
struct StoredHomeRow {
    item_id: String,
    source_media_path: Option<String>,
    tracks: Vec<SubtitleTrackRow>,
    recent_jobs: Vec<JobRow>,
    active: bool,
    publication: Option<StoredPreviewPublication>,
    native_mix: Option<DesktopDubMixOutput>,
    native_export: Option<DesktopDubExportOutput>,
    continuation: Option<DesktopLocalizationContinuation>,
}

#[derive(Deserialize)]
struct LocalImportMatch {
    id: String,
    media_path: String,
}

#[derive(Deserialize)]
struct PendingLocalImport {
    id: String,
    params_json: String,
}

#[derive(Deserialize)]
struct StoredPreviewPublication {
    generation_id: String,
    artifact_path: String,
    artifact_bytes: i64,
    artifact_sha256: String,
    phase: String,
}

impl StoredHomeRow {
    fn into_home_row(self) -> DesktopLocalizationHomeRow {
        use DesktopLocalizationPreview::{CanonicalAbsence, Committed, LineageFailure};
        let preview = match (self.active, self.publication) {
            (false, _) => CanonicalAbsence,
            (true, None) => LineageFailure(
                "active localization preview does not resolve to its exact publication lineage".into(),
            ),
            (true, Some(row)) if row.phase != "committed" => LineageFailure(format!(
                "active localization preview references non-committed publication phase {}", row.phase,
            )),
            (true, Some(row)) if row.artifact_bytes < 0 => LineageFailure(
                "active localization preview artifact size is invalid".into(),
            ),
            (true, Some(row)) => Committed {
                generation_id: row.generation_id,
                artifact_path: row.artifact_path,
                artifact_bytes: row.artifact_bytes as u64,
                artifact_sha256: row.artifact_sha256,
            },
        };
        let recent_jobs = self.recent_jobs.into_iter().map(|mut job| {
            job.track = jobs::durable_job_track_label(Some(&job.track));
            job
        }).collect();
        DesktopLocalizationHomeRow {
            item_id: self.item_id,
            source_media_path: self.source_media_path,
            tracks: self.tracks,
            recent_jobs,
            preview,
            continuation: self.continuation,
            native_mix: self.native_mix,
            native_export: self.native_export,
        }
    }
}

impl SurrealTrial {
    pub(crate) fn localization_query<T: DeserializeOwned>(&self, sql: &str, params: Value) -> Result<T, String> {
        let payload = self.query(sql, params)?.pop().ok_or("Missing Localization Studio response")?;
        serde_json::from_value(payload).map_err(|_| "Invalid Localization Studio response".into())
    }

    pub fn desktop_localization_workspace(
        &self, offset: usize, limit: usize,
    ) -> Result<WorkspacePage, String> {
        self.localization_query(WORKSPACE_PAGE, json!({
            "offset": offset.min(i64::MAX as usize),
            "limit": limit.clamp(1, 500),
        }))
    }

    pub fn desktop_import_local_file(
        &self,
        paths: &AppPaths,
        path: &str,
        add_to_localization_workspace: bool,
        apply_batch_on_import: bool,
    ) -> Result<JobRow, String> {
        let (job, created) = self.publish_local_import(
            paths, path, add_to_localization_workspace, apply_batch_on_import,
        )?;
        // The import is published and its locks are released; follow-up work never undoes it.
        if created {
            self.apply_import_automation(paths, &job, apply_batch_on_import);
        }
        Ok(job)
    }

    /// Publishes the import and reports whether it created a new library item.
    fn publish_local_import(
        &self,
        paths: &AppPaths,
        path: &str,
        add_to_localization_workspace: bool,
        apply_batch_on_import: bool,
    ) -> Result<(JobRow, bool), String> {
        let source = if self_contained_profile(paths) {
            let root = profile_root(paths)?;
            let source = localization_profile_file(paths, path.trim())?
                .canonicalize().map_err(|error| error.to_string())?;
            if !source.starts_with(&root) {
                return Err("Local import source is outside the isolated profile".into());
            }
            source
        } else {
            // The installed profile references the chosen file in place under its canonical
            // path, exactly as the SQLite import does; the file is only ever read.
            if path.trim().is_empty() {
                return Err("import path is required".into());
            }
            let source = Path::new(path.trim()).canonicalize().map_err(|error| error.to_string())?;
            if !fs::metadata(&source).map_err(|error| error.to_string())?.is_file() {
                return Err("Local import source is not a regular file".into());
            }
            source
        };
        let canonical = source.to_string_lossy().into_owned();
        let _prepare = LOCAL_IMPORT_PREPARATION.lock()
            .map_err(|_| "Local import preparation lock was poisoned")?;
        let mut candidates = Vec::new();
        let existing = if add_to_localization_workspace {
            if let Some(pending) = self.pending_local_import(&source)? {
                return Ok((pending, false));
            }
            candidates.push(canonical.clone());
            let ordinary = ordinary_path(&source).to_string_lossy();
            if !canonical.eq_ignore_ascii_case(&ordinary) {
                candidates.push(ordinary.into_owned());
            }
            match self.find_local_import_candidates(&candidates)? {
                Some(id) => Some(id),
                None => {
                    let historical = historical_local_import_candidates(paths, &candidates)?;
                    let matched = self.find_local_import_candidates(&historical)?;
                    candidates.extend(historical);
                    matched
                }
            }
        } else {
            None
        };
        let (mut item_id, mut prepared) = if let Some(item_id) = existing {
            (item_id, None)
        } else {
            localization_owned_directory(paths, &["derived", "items"])?;
            localization_owned_directory(paths, &["cache", "thumbs"])?;
            let item = library::prepare_isolated_local_media_item(paths, &source, &canonical)
                .map_err(|error| error.to_string())?;
            (item.id.clone(), Some(item))
        };
        let _guard = self.lock_trial_work()?;
        if let Some(pending) = self.pending_local_import(&source)? {
            return Ok((pending, false));
        }
        if add_to_localization_workspace && prepared.is_some() {
            if let Some(existing_id) = self.find_local_import_candidates(&candidates)? {
                item_id = existing_id;
                prepared = None;
            }
        }

        let id = uuid::Uuid::new_v4().to_string();
        let now = now_ms();
        let params_json = serde_json::to_string(&ImportLocalParams {
            path: canonical,
            add_to_localization_workspace,
            apply_batch_on_import,
            reuse_existing_item: prepared.is_none(),
            duplicate_of_item_id: prepared.is_none().then(|| item_id.clone()),
        }).map_err(|error| error.to_string())?;
        let track = if add_to_localization_workspace { "localization" } else { "other_video" };
        let job = json!({
            "vv_id":id, "type":"import_local", "track":track, "lane":"single",
            "status":"succeeded", "progress":1.0, "attempt_no":1, "created_at_ms":now,
            "started_at_ms":now, "finished_at_ms":now, "logs_path":format!("logs/jobs/{id}.jsonl"),
            "batch_id":(apply_batch_on_import && prepared.is_some()).then(|| uuid::Uuid::new_v4().to_string()),
            "app_busy_attempts":0,
        });
        let created = prepared.is_some();
        let new_item = prepared.map(|item| {
            let mut row = json!({
                "vv_id":item.id, "created_at_ms":item.created_at_ms, "source_type":item.source_type,
                "source_uri":item.source_uri, "title":item.title, "media_path":item.media_path,
                "duration_ms":item.duration_ms, "width":item.width, "height":item.height,
                "container":item.container, "video_codec":item.video_codec, "audio_codec":item.audio_codec,
                "thumbnail_path":item.thumbnail_path,
            });
            bind_literal_text_fields(&mut row)?;
            Ok::<_, String>(row)
        }).transpose()?;
        self.query(PUBLISH_LOCAL_IMPORT, json!({
            "new_item":new_item, "item_id":item_id, "workspace":add_to_localization_workspace,
            "workspace_key":localization_record_key(&[&item_id])?,
            "job":job, "job_id":id, "params_json":format!("~{params_json}"), "now":now,
        }))?;
        let receipt = self.read_local_import_job(&id)?;
        if receipt.item_id.as_deref() != Some(item_id.as_str()) || receipt.status != jobs::JobStatus::Succeeded {
            return Err("Local import receipt did not match the published item".into());
        }
        Ok((receipt, created))
    }

    /// Queues what the saved batch-on-import rules ask for after a new item was imported. A
    /// follow-up that cannot be queued is reported on the import job, which stays succeeded.
    fn apply_import_automation(&self, paths: &AppPaths, job: &JobRow, apply_batch_on_import: bool) {
        let Some(item_id) = job.item_id.as_deref() else { return };
        let rules = match import_automation_rules(paths) {
            Ok(rules) => rules,
            Err(error) => {
                import_job_log(paths, &job.id, "warn", "batch_on_import_rules_unreadable", json!({"error": error}));
                return;
            }
        };
        let Some(plan) = import_automation(&rules) else { return };
        let rules = json!({
            "auto_asr":rules.auto_asr, "auto_translate":rules.auto_translate, "auto_separate":rules.auto_separate,
            "auto_diarize":rules.auto_diarize, "auto_dub_preview":rules.auto_dub_preview,
        });
        if !apply_batch_on_import {
            import_job_log(paths, &job.id, "info", "batch_on_import_suppressed",
                json!({"reason":"disabled_for_this_import", "rules":rules}));
            return;
        }
        let mut queued = Vec::new();
        let mut failures = Vec::new();
        let mut record = |stage: &str, result: Result<Vec<JobRow>, String>| match result {
            Ok(jobs) => queued.extend(jobs.into_iter().map(|next| json!({"stage":stage, "job_id":next.id}))),
            Err(error) => failures.push(format!("{stage}: {error}")),
        };
        // Same order as the SQLite import job: separation first, then transcription.
        if plan.standalone_separation {
            record("separation", self.desktop_enqueue_separation_standalone(
                paths, item_id.to_owned(), IMPORT_SEPARATION_BACKEND,
            ).map(|job| vec![job]));
        }
        if plan.standalone_asr {
            record("asr", self.desktop_enqueue_asr(paths, item_id.to_owned(), None).map(|job| vec![job]));
        }
        if let Some(output_mode) = plan.run_output_mode {
            let batch_id = job.batch_id.clone().filter(|batch| !batch.trim().is_empty())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            record("localization_run", self.desktop_start_localization_run_in_batch(
                paths, import_run_request(item_id, output_mode), batch_id,
            ).and_then(|run| if run.queued_jobs.is_empty() { Err(run.notes.join(" ")) } else { Ok(run.queued_jobs) }));
        }
        import_job_log(paths, &job.id, "info", "batch_on_import_rules_applied", json!({
            "batch_id":job.batch_id, "rules":rules, "queued":queued,
            "source_diarization_skipped":plan.source_diarization_skipped,
        }));
        if failures.is_empty() {
            return;
        }
        let reason = format!("Batch-on-import follow-up could not be queued ({})", failures.join("; "));
        let marked = self.lock_trial_work().and_then(|_writer| {
            self.query(IMPORT_FOLLOW_UP_WARNING, json!({"id":job.id, "reason":format!("~{reason}")}))
        });
        import_job_log(paths, &job.id, "warn", "batch_on_import_follow_up_failed", json!({
            "reason":reason, "recorded_on_job":marked.is_ok(),
        }));
    }

    fn pending_local_import(&self, path: &Path) -> Result<Option<JobRow>, String> {
        let wanted = jobs::import_path_match_key(&ordinary_path(path).to_string_lossy());
        let rows: Vec<PendingLocalImport> = self.localization_query(LOCAL_IMPORT_PENDING, json!({}))?;
        for row in rows {
            let Ok(params) = serde_json::from_str::<ImportLocalParams>(&row.params_json) else { continue };
            let candidate = jobs::import_path_match_key(&ordinary_path(Path::new(&params.path)).to_string_lossy());
            if params.add_to_localization_workspace && candidate == wanted {
                return self.read_local_import_job(&row.id).map(Some);
            }
        }
        Ok(None)
    }

    fn find_local_import_candidates(&self, candidates: &[String]) -> Result<Option<String>, String> {
        if candidates.is_empty() {
            return Ok(None);
        }
        let bound: Vec<_> = candidates.iter().map(|path| format!("~{}", path.to_lowercase())).collect();
        let rows: Vec<LocalImportMatch> = self.localization_query(LOCAL_IMPORT_MATCH, json!({"bound": bound}))?;
        Ok(candidates.iter().find_map(|candidate| {
            rows.iter().find(|item| item.media_path.eq_ignore_ascii_case(candidate))
                .map(|item| item.id.clone())
        }))
    }

    fn read_local_import_job(&self, id: &str) -> Result<JobRow, String> {
        let rows = self.desktop_jobs_by_exact_ids(std::iter::once(id))?;
        let [row]: [JobRow; 1] = rows.try_into()
            .map_err(|_| "Local import job could not be read back")?;
        if row.job_type != "import_local" {
            return Err("Local import receipt did not match the requested job".into());
        }
        Ok(row)
    }

    pub fn desktop_localization_tracks(&self, item_id: &str) -> Result<Vec<SubtitleTrackRow>, String> {
        self.localization_query(TRACKS, identifier_binding(item_id))
    }

    pub(crate) fn desktop_localization_track(&self, track_id: &str) -> Result<Option<SubtitleTrackRow>, String> {
        self.localization_query(TRACK_BY_ID, json!({"key": localization_record_key(&[track_id])?}))
    }

    pub fn desktop_localization_load_track(
        &self, paths: &AppPaths, track_id: &str,
    ) -> Result<SubtitleDocument, String> {
        let track = self.desktop_localization_track(track_id)?.ok_or("Subtitle track not found")?;
        let path = localization_profile_file(paths, &track.path)?;
        subtitle_tracks::load_document_from_path(&path).map_err(|error| error.to_string())
    }

    pub fn desktop_localization_save_track(
        &self, paths: &AppPaths, track_id: &str, document: SubtitleDocument,
    ) -> Result<SubtitleTrackRow, String> {
        let _publication = subtitle_tracks::lock_version_publication();
        let base = self.desktop_localization_track(track_id)?.ok_or("Subtitle track not found")?;
        let document = subtitle_tracks::prepare_version_document(&base, document)
            .map_err(|error| error.to_string())?;
        let contents = subtitles::render_artifacts(&document).map_err(|error| error.to_string())?;
        let mut binding = identifier_binding(&base.item_id);
        binding["kind"] = json!(format!("~{}", base.kind));
        binding["lang"] = json!(format!("~{}", base.lang));
        binding["format"] = json!(format!("~{}", base.format));
        let versions: Vec<i64> = self.localization_query(NEXT_TRACK_VERSION, binding.clone())?;
        let version = versions.first().copied().unwrap_or(0).max(base.version)
            .checked_add(1).ok_or("Subtitle version limit reached")?;
        let new_id = uuid::Uuid::new_v4().to_string();
        let directory = subtitle_output_directory(paths, &base.item_id, &new_id)?;
        let stem = subtitle_tracks::versionless_stem(Path::new(&base.path))
            .filter(|stem| !stem.is_empty() && !stem.chars().any(|ch| {
                ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            }))
            .unwrap_or_else(|| "track".into());
        let artifacts = ["json", "srt", "vtt"].map(|extension| directory.join(format!("{stem}.v{version}.{extension}")));
        if let Err(error) = write_subtitle_artifacts(&artifacts, contents) {
            remove_unpublished_subtitles(&directory, &artifacts);
            return Err(error);
        }
        let path = artifacts[0].to_string_lossy().into_owned();
        let expected = SubtitleTrackRow {
            id: new_id,
            item_id: base.item_id,
            kind: base.kind,
            lang: base.lang,
            format: base.format,
            path,
            created_by: "user".into(),
            version,
        };
        binding["base_key"] = json!(localization_record_key(&[track_id])?);
        binding["key"] = json!(localization_record_key(&[&expected.id])?);
        binding["track_id"] = json!(&expected.id);
        binding["path"] = json!(format!("~{}", expected.path));
        binding["version"] = json!(version);
        let published = self.lock_trial_work().and_then(|_guard| {
            self.query(PUBLISH_TRACK_VERSION, binding).map(|_| ())
        });
        match self.desktop_localization_track(&expected.id) {
            Ok(Some(saved)) if saved == expected => Ok(saved),
            Ok(None) => {
                remove_unpublished_subtitles(&directory, &artifacts);
                Err(published.err().unwrap_or_else(|| "Saved subtitle version could not be read back".into()))
            }
            Ok(Some(_)) | Err(_) => Err("Saved subtitle version could not be independently reconciled".into()),
        }
    }

    pub fn desktop_localization_speakers(&self, item_id: &str) -> Result<Vec<ItemSpeakerSetting>, String> {
        let rows: Vec<StoredSpeaker> = self.localization_query(SPEAKERS, identifier_binding(item_id))?;
        Ok(rows.into_iter().map(StoredSpeaker::into_settings).collect())
    }

    pub fn desktop_localization_voice_plan(&self, item_id: &str) -> Result<Option<ItemVoicePlan>, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let mut rows: Vec<ItemVoicePlan> = self.localization_query(VOICE_PLAN, identifier_binding(item_id))?;
        Ok(rows.pop())
    }

    pub fn desktop_localization_home_rows(
        &self, item_ids: &[String],
    ) -> Result<Vec<DesktopLocalizationHomeRow>, String> {
        let items: Vec<_> = item_ids.iter().take(40).map(|id| identifier_binding(id)).collect();
        let rows: Vec<StoredHomeRow> = self.localization_query(HOME_ROWS, json!({"items": items}))?;
        Ok(rows.into_iter().map(StoredHomeRow::into_home_row).collect())
    }

    pub fn desktop_localization_speaker_upsert(
        &self, item_id: &str, speaker_key: &str, update: DesktopSpeakerUpdate,
    ) -> Result<ItemSpeakerSetting, String> {
        let item_id = item_id.trim();
        let speaker_key = speaker_key.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        if speaker_key.is_empty() {
            return Err("speaker_key is empty".into());
        }
        let normalize = speakers::normalize_optional_string;
        let original_path = normalize(update.tts_voice_profile_path);
        let paths = speakers::normalize_profile_paths(original_path.clone(), update.tts_voice_profile_paths);
        let profile_path = paths.first().cloned().or(original_path);
        let patch = json!({
            "speaker_key": speaker_key,
            "display_name": normalize(update.display_name),
            "voice_profile_id": normalize(update.voice_profile_id),
            "tts_voice_id": normalize(update.tts_voice_id),
            "tts_voice_profile_path": profile_path,
            "tts_voice_profile_paths_json": speakers::encode_profile_paths(&paths),
            "style_preset": normalize(update.style_preset),
            "prosody_preset": normalize(update.prosody_preset),
            "pronunciation_overrides": normalize(update.pronunciation_overrides),
            "render_mode": normalize(update.render_mode),
            "subtitle_prosody_mode": normalize(update.subtitle_prosody_mode),
        });
        let _guard = self.lock_trial_work()?;
        self.upsert_localization_setting(
            "item_speaker", &localization_record_key(&[item_id, speaker_key])?, item_id, patch,
        )?;
        self.desktop_localization_speakers(item_id)?.into_iter()
            .find(|speaker| speaker.speaker_key == speaker_key)
            .ok_or_else(|| "Saved speaker settings could not be read back".into())
    }

    pub fn desktop_localization_voice_plan_upsert(
        &self, item_id: &str, update: ItemVoicePlanUpsert,
    ) -> Result<ItemVoicePlan, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let normalize = voice_plans::normalize_optional_string;
        let patch = json!({
            "goal": voice_plans::normalize_goal(update.goal.as_deref()),
            "preferred_backend_id": normalize(update.preferred_backend_id),
            "fallback_backend_id": normalize(update.fallback_backend_id),
            "selected_candidate_id": normalize(update.selected_candidate_id),
            "selected_variant_label": normalize(update.selected_variant_label),
            "notes": normalize(update.notes),
        });
        let _guard = self.lock_trial_work()?;
        self.upsert_localization_setting(
            "item_voice_plan", &localization_record_key(&[item_id])?, item_id, patch,
        )?;
        self.desktop_localization_voice_plan(item_id)?
            .ok_or_else(|| "Saved voice plan could not be read back".into())
    }

    pub fn desktop_localization_voice_plan_delete(&self, item_id: &str) -> Result<(), String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let _guard = self.lock_trial_work()?;
        self.query("DELETE type::record('item_voice_plan', $key) RETURN NONE;",
            json!({"key": localization_record_key(&[item_id])?}))?;
        Ok(())
    }

    fn upsert_localization_setting(
        &self, table: &str, key: &str, item_id: &str, mut patch: Value,
    ) -> Result<(), String> {
        bind_literal_text_fields(&mut patch)?;
        let mut bindings = identifier_binding(item_id);
        bindings["table"] = json!(table);
        bindings["key"] = json!(key);
        bindings["patch"] = patch;
        bindings["now"] = json!(now_ms());
        self.query(r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = SELECT VALUE vv_id FROM ONLY type::record('library_item', $item_id);
IF $item = NONE OR $item = NULL { THROW 'Localization workspace item does not exist'; };
LET $record = type::record($table, $key);
LET $created = SELECT VALUE created_at_ms FROM ONLY $record;
LET $decoded = object::from_entries(object::entries($patch).map(|$field| [
    $field[0], IF type::is_string($field[1]) {
        IF string::starts_with($field[1], '~') { string::slice($field[1], 1) } ELSE { $field[1] }
    } ELSE { $field[1] }
]));
UPSERT $record MERGE object::extend($decoded, {
    item_id: $item_id, created_at_ms: $created ?? $now, updated_at_ms: $now
}) RETURN NONE;
COMMIT TRANSACTION;
"#, bindings)?;
        Ok(())
    }

    pub fn desktop_voice_library_list(
        &self, paths: &AppPaths, kind: Option<&str>,
    ) -> Result<Vec<VoiceLibraryProfile>, String> {
        let kind = voice_library::normalize_profile_kind_opt(kind).map_err(|error| error.to_string())?;
        let sql = format!(r#"
LET $read_profiles = |$filter| {{
    LET $profiles = SELECT {VOICE_COLUMNS} FROM voice_library_profile
        WHERE $filter = NULL OR $filter = NONE OR kind = $filter;
    RETURN $profiles.map(|$profile| {{
        LET $counts = SELECT VALUE count() FROM voice_library_reference
            WHERE profile_id = $profile.id GROUP ALL;
        RETURN object::extend($profile, {{ reference_count: $counts[0] ?? 0 }});
    }});
}};
RETURN $read_profiles($kind);
"#);
        let rows: Vec<StoredVoiceProfile> = self.localization_query(&sql, json!({"kind": kind}))?;
        let mut profiles: Vec<_> = rows.into_iter().map(|row| row.into_profile(paths)).collect();
        profiles.sort_by(|left, right| {
            right.updated_at_ms.cmp(&left.updated_at_ms)
                .then_with(|| left.name.to_ascii_lowercase().cmp(&right.name.to_ascii_lowercase()))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(profiles)
    }

    pub fn desktop_voice_library_get(
        &self, paths: &AppPaths, profile_id: &str,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let profile_id = profile_id.trim();
        if profile_id.is_empty() {
            return Err("profile_id is empty".into());
        }
        let sql = format!(r#"
LET $read_profile = |$id| {{
    LET $profiles = SELECT {VOICE_COLUMNS}, 0 AS reference_count
        FROM voice_library_profile WHERE vv_id = $id LIMIT 1;
    LET $references = SELECT profile_id, reference_id, label, path, sort_order, created_at_ms, updated_at_ms
        FROM voice_library_reference WHERE profile_id = $id
        ORDER BY sort_order ASC, created_at_ms ASC;
    RETURN {{ profile: $profiles[0], references: $references }};
}};
LET $id = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
RETURN $read_profile($id);
"#);
        let detail: StoredVoiceDetail = self.localization_query(&sql, identifier_binding(profile_id))?;
        let mut profile = detail.profile.ok_or("Query returned no rows")?.into_profile(paths);
        if !detail.references.is_empty() {
            profile.tts_voice_profile_paths = detail.references.iter().map(|reference| reference.path.clone()).collect();
        }
        profile.tts_voice_profile_path = profile.tts_voice_profile_paths.first().cloned()
            .or(profile.tts_voice_profile_path);
        profile.reference_count = detail.references.len();
        Ok(VoiceLibraryProfileDetail { profile, references: detail.references })
    }
}

fn historical_local_import_candidates(paths: &AppPaths, candidates: &[String]) -> Result<Vec<String>, String> {
    let config = paths.root_aliases_config_path();
    match fs::symlink_metadata(&config) {
        Ok(_) => { localization_profile_file(paths, &config.to_string_lossy())?; }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    }
    let aliases = crate::root_rebind::load_root_aliases(paths).map_err(|error| error.to_string())?;
    let mut historical = Vec::new();
    for candidate in candidates {
        historical.extend(crate::root_rebind::historical_alias_candidates(&aliases.aliases, candidate)
            .map_err(|error| error.to_string())?);
    }
    historical.sort_by_key(|candidate| candidate.to_ascii_lowercase());
    historical.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    Ok(historical)
}

pub(crate) fn identifier_binding(value: &str) -> Value {
    let uuid_reference = is_native_uuid(value);
    let bound = if uuid_reference { value.to_owned() } else { format!("~{value}") };
    json!({"bound": bound, "uuid_reference": uuid_reference})
}

fn is_native_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|uuid| uuid.to_string() == value)
}

pub(crate) fn localization_record_key(parts: &[&str]) -> Result<String, String> {
    let values: Vec<_> = parts.iter().map(|value| ["str", *value]).collect();
    let bytes = serde_json::to_vec(&values).map_err(|_| "Could not encode Localization Studio key")?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

pub(crate) fn bind_literal_text_fields(value: &mut Value) -> Result<(), String> {
    let fields = value.as_object_mut().ok_or("Invalid Localization Studio record")?;
    for (name, field) in fields {
        if let Some(value) = field.as_str() {
            if !name.ends_with("_id") || !is_native_uuid(value) {
                *field = Value::String(format!("~{value}"));
            }
        }
    }
    Ok(())
}

fn import_automation_rules(paths: &AppPaths) -> Result<config::BatchOnImportRules, String> {
    let path = paths.batch_on_import_rules_path();
    let parent = path.parent().ok_or("Missing batch-on-import configuration directory")?;
    match fs::symlink_metadata(parent) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.to_string()),
        Ok(_) if !reject_reparse(parent)?.is_dir() => {
            return Err("Batch-on-import configuration path is not a directory".into());
        }
        Ok(_) => {}
    }
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.to_string()),
        Ok(_) if !reject_reparse(&path)?.is_file() => {
            return Err("Batch-on-import configuration is not a file".into());
        }
        Ok(_) => {}
    }
    config::load_batch_on_import_rules(paths).map_err(|error| error.to_string())
}

/// The SQLite import job separates with Spleeter; the same backend is requested here.
const IMPORT_SEPARATION_BACKEND: &str = "spleeter";

/// What a newly imported item queues for the saved batch-on-import rules.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ImportAutomation {
    /// Output mode of the Localization run to start, when the rules need a chain of stages.
    run_output_mode: Option<&'static str>,
    standalone_separation: bool,
    standalone_asr: bool,
    /// Speaker detection of the source subtitles exists only as a stage of a dub run.
    source_diarization_skipped: bool,
}

pub(crate) fn import_automation(rules: &config::BatchOnImportRules) -> Option<ImportAutomation> {
    if !(rules.auto_asr || rules.auto_translate || rules.auto_separate
        || rules.auto_diarize || rules.auto_dub_preview)
    {
        return None;
    }
    if rules.auto_dub_preview {
        // The dub run transcribes, translates, labels speakers, separates, mixes and muxes.
        return Some(ImportAutomation {
            run_output_mode: Some("dub"), standalone_separation: false, standalone_asr: false,
            source_diarization_skipped: false,
        });
    }
    Some(ImportAutomation {
        run_output_mode: rules.auto_translate.then_some("subtitles"),
        standalone_separation: rules.auto_separate,
        standalone_asr: !rules.auto_translate && (rules.auto_asr || rules.auto_diarize),
        source_diarization_skipped: rules.auto_diarize,
    })
}

pub(crate) fn import_run_request(item_id: &str, output_mode: &str) -> jobs::LocalizationRunRequest {
    jobs::LocalizationRunRequest {
        item_id: item_id.to_owned(),
        asr_lang: None,
        separation_backend: Some(IMPORT_SEPARATION_BACKEND.into()),
        output_mode: Some(output_mode.into()),
        queue_export_pack: false,
        queue_qc: false,
        speaker_count: jobs::DiarizationSpeakerCountRequest::default(),
    }
}

/// Best-effort line in the import job's own log file, in the shared job-log line format.
fn import_job_log(paths: &AppPaths, job_id: &str, level: &str, event: &str, data: Value) {
    let Ok(directory) = localization_owned_directory(paths, &["logs", "jobs"]) else { return };
    let line = json!({"ts_ms":now_ms(), "job_id":job_id, "level":level, "event":event, "data":data});
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true)
        .open(directory.join(format!("{job_id}.jsonl")))
    {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

pub(crate) fn profile_root(paths: &AppPaths) -> Result<PathBuf, String> {
    paths.base_dir.canonicalize().map_err(|error| error.to_string())
}

#[cfg(windows)]
pub(crate) fn ordinary_path(path: &Path) -> &Path {
    dunce::simplified(path)
}

#[cfg(not(windows))]
pub(crate) fn ordinary_path(path: &Path) -> &Path {
    path
}

pub(crate) fn strip_profile_prefix<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    path.strip_prefix(root)
        .or_else(|_| ordinary_path(path).strip_prefix(ordinary_path(root)))
        .ok()
}

pub(crate) fn reject_reparse(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Localization path uses a reparse point".into());
        }
    }
    if metadata.file_type().is_symlink() {
        return Err("Localization path uses a symbolic link".into());
    }
    Ok(metadata)
}

pub fn localization_profile_file(paths: &AppPaths, path: &str) -> Result<PathBuf, String> {
    let root = profile_root(paths)?;
    let path = Path::new(path);
    let relative = strip_profile_prefix(path, &root)
        .ok_or("Localization file is outside the isolated profile")?;
    regular_file_under(root, relative)
}

fn regular_file_under(root: PathBuf, relative: &Path) -> Result<PathBuf, String> {
    let mut current = root;
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err("Invalid localization file path".into());
        };
        current.push(part);
        reject_reparse(&current)?;
    }
    if !reject_reparse(&current)?.is_file() {
        return Err("Localization output is not a file".into());
    }
    Ok(current)
}

/// Copy, rehearsal and proof profiles carry their runtime inside the profile folder and may use
/// nothing outside it. Only the installed profile keeps its tools and library media elsewhere.
pub(crate) fn self_contained_profile(paths: &AppPaths) -> bool {
    paths.runtime_mode() == RuntimeMode::Isolated
        || strip_profile_prefix(paths.runtime_root(), &paths.base_dir).is_some()
}

/// Returns the trusted root that owns a tool, interpreter or model path, with the path's
/// remainder below it: the profile, or for an installed profile its managed runtime generation.
pub(crate) fn localization_runtime_root<'a>(
    paths: &AppPaths, path: &'a Path,
) -> Result<(PathBuf, &'a Path), String> {
    let profile = profile_root(paths)?;
    if let Some(relative) = strip_profile_prefix(path, &profile) {
        return Ok((profile, relative));
    }
    if self_contained_profile(paths) {
        return Err("Localization file is outside the isolated profile".into());
    }
    let generation = paths.runtime_generation_root();
    let runtime = generation.canonicalize()
        .map_err(|error| format!("The managed runtime is unavailable: {error}"))?;
    let relative = strip_profile_prefix(path, generation)
        .or_else(|| strip_profile_prefix(path, &runtime))
        .ok_or("Localization tool is outside the profile and its managed runtime")?;
    Ok((runtime, relative))
}

/// Tool, interpreter and model files. Derived outputs and profile-owned files keep using
/// `localization_profile_file`.
pub fn localization_runtime_file(paths: &AppPaths, path: &str) -> Result<PathBuf, String> {
    let (root, relative) = localization_runtime_root(paths, Path::new(path))?;
    regular_file_under(root, relative)
}

/// Read-only media inputs: an item's source media or a local import source. An installed
/// profile keeps its library outside the profile, so the stored path is resolved through the
/// active drive aliases and returned as resolved, never canonicalized or written.
pub fn localization_media_input(paths: &AppPaths, stored: &str) -> Result<PathBuf, String> {
    if self_contained_profile(paths) {
        return localization_profile_file(paths, stored);
    }
    let stored = Path::new(stored.trim());
    if !stored.is_absolute() {
        return Err("Localization media path is not absolute".into());
    }
    let resolved = crate::root_rebind::resolve_active_alias_path(paths, stored, false)
        .map_err(|error| error.to_string())?;
    match fs::metadata(&resolved) {
        Ok(metadata) if metadata.is_file() => Ok(resolved),
        Ok(_) => Err("Localization media is not a regular file".into()),
        Err(error) => Err(format!("Localization media is unavailable: {error}")),
    }
}

pub fn localization_preview_profile_path(
    paths: &AppPaths,
    item_id: &str,
    preview: DesktopLocalizationPreview,
) -> Result<Option<PathBuf>, String> {
    match preview {
        DesktopLocalizationPreview::CanonicalAbsence => Ok(None),
        DesktopLocalizationPreview::LineageFailure(error) => Err(error),
        DesktopLocalizationPreview::Committed {
            generation_id, artifact_path, artifact_bytes, artifact_sha256,
        } => {
            let artifact = localization_profile_file(paths, &artifact_path)?;
            jobs::verify_localization_preview_artifact_for_consumer(
                paths, item_id, None, &generation_id, &artifact, artifact_bytes, &artifact_sha256,
            ).map_err(|error| error.to_string())?;
            Ok(Some(artifact))
        }
    }
}

fn subtitle_output_directory(paths: &AppPaths, item_id: &str, track_id: &str) -> Result<PathBuf, String> {
    if item_id.is_empty() || !item_id.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
    }) {
        return Err("Invalid localization item ID for subtitle output".into());
    }
    let mut directory = localization_owned_directory(paths, &["derived", "items", item_id, "subtitles"])?;
    directory.push(track_id);
    fs::create_dir(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

pub(crate) fn localization_owned_directory(paths: &AppPaths, parts: &[&str]) -> Result<PathBuf, String> {
    let mut directory = profile_root(paths)?;
    for part in parts {
        directory.push(part);
        match fs::create_dir(&directory) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(error) => return Err(error.to_string()),
        }
        if !reject_reparse(&directory)?.is_dir() {
            return Err("Localization output path is not a directory".into());
        }
    }
    Ok(directory)
}

pub(crate) fn write_subtitle_artifacts(paths: &[PathBuf; 3], contents: [String; 3]) -> Result<(), String> {
    for (path, text) in paths.iter().zip(contents) {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(path)
            .map_err(|error| error.to_string())?;
        file.write_all(text.as_bytes()).and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn remove_unpublished_subtitles(directory: &Path, paths: &[PathBuf; 3]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
    let _ = fs::remove_dir(directory);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_editor_keys_match_migrated_sqlite_primary_keys() {
        assert_eq!(
            localization_record_key(&["legacy", "speaker : with space"]).unwrap(),
            "1d1057049144810e4d3acfdc6e8e25897fd6340a4a3384a69edad1ea26c5f1ba",
        );
        assert_eq!(
            localization_record_key(&["legacy"]).unwrap(),
            "956c20836ba36db5d87a03f1c18d0f123a29998b2ecc298323609c925cd15ee4",
        );
        assert_eq!(identifier_binding("person : record")["bound"], "~person : record");
    }

    #[test]
    fn localization_file_guard_never_opens_an_external_track() {
        let fixture = tempfile::tempdir().unwrap();
        let profile = fixture.path().join("profile");
        fs::create_dir(&profile).unwrap();
        let paths = AppPaths::new(profile.clone());
        let local = profile.join("track.json");
        let external = fixture.path().join("external.json");
        fs::write(&local, "{}").unwrap();
        fs::write(&external, "{}").unwrap();
        assert_eq!(
            localization_profile_file(&paths, &local.to_string_lossy()).unwrap(),
            local.canonicalize().unwrap(),
        );
        assert!(localization_profile_file(&paths, &external.to_string_lossy()).is_err());
        let traversal = profile.join("..").join("external.json");
        assert!(localization_profile_file(&paths, &traversal.to_string_lossy()).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn localization_file_guard_accepts_long_verbatim_paths_inside_the_profile() {
        let fixture = tempfile::tempdir().unwrap();
        let profile = fixture.path().join("profile");
        fs::create_dir(&profile).unwrap();
        let paths = AppPaths::new(profile.clone());
        let root = profile.canonicalize().unwrap();
        let directory = root.join("a".repeat(110)).join("b".repeat(110));
        fs::create_dir_all(&directory).unwrap();
        let wav = directory.join("voice_reference.wav");
        fs::write(&wav, b"fixture").unwrap();
        assert!(wav.to_string_lossy().len() > 260);
        assert_eq!(localization_profile_file(&paths, &wav.to_string_lossy()).unwrap(), wav);
        let external = fixture.path().canonicalize().unwrap().join("other").join("x".repeat(240));
        assert!(strip_profile_prefix(&external, &root).is_none());
    }

    /// Installed layout: user data and the managed runtime generation are sibling trees.
    fn installed_fixture(fixture: &Path) -> (AppPaths, PathBuf, PathBuf) {
        let profile = fixture.join("roaming");
        let generation = fixture.join("local").join("runtime").join("generations").join("test-runtime");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(generation.join("tools").join("ffmpeg")).unwrap();
        (AppPaths::managed_for_test(profile.clone(), generation.clone()), profile, generation)
    }

    #[test]
    fn isolated_profile_rejects_external_tools_and_media() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let profile = root.join("profile");
        fs::create_dir(&profile).unwrap();
        let paths = AppPaths::new(profile.clone());
        assert!(self_contained_profile(&paths));
        let local = profile.join("media.mkv");
        let external = root.join("external.mkv");
        fs::write(&local, b"fixture").unwrap();
        fs::write(&external, b"fixture").unwrap();
        let local = local.to_string_lossy();
        let external = external.to_string_lossy();
        let owned = profile.join("media.mkv");
        assert_eq!(localization_runtime_file(&paths, &local).unwrap(), owned);
        assert_eq!(localization_media_input(&paths, &local).unwrap(), owned);
        assert!(localization_runtime_file(&paths, &external).is_err());
        assert!(localization_media_input(&paths, &external).is_err());
        let traversal = profile.join("..").join("external.mkv");
        assert!(localization_runtime_file(&paths, &traversal.to_string_lossy()).is_err());
        assert!(localization_media_input(&paths, &traversal.to_string_lossy()).is_err());
    }

    #[test]
    fn installed_profile_accepts_tools_only_inside_the_profile_or_its_runtime_generation() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let (paths, profile, generation) = installed_fixture(&root);
        assert!(!self_contained_profile(&paths));
        let tool = paths.ffmpeg_bin_path();
        assert!(tool.starts_with(&generation));
        fs::write(&tool, b"tool").unwrap();
        assert_eq!(
            localization_runtime_file(&paths, &tool.to_string_lossy()).unwrap(),
            tool.canonicalize().unwrap(),
        );
        let owned = profile.join("glossary.json");
        fs::write(&owned, "{}").unwrap();
        assert_eq!(
            localization_runtime_file(&paths, &owned.to_string_lossy()).unwrap(),
            owned.canonicalize().unwrap(),
        );
        // A sibling generation and an unrelated folder are outside both trusted roots.
        let sibling = generation.with_file_name("other-runtime").join("tool.exe");
        let external = root.join("external.exe");
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::write(&sibling, b"tool").unwrap();
        fs::write(&external, b"tool").unwrap();
        assert!(localization_runtime_file(&paths, &sibling.to_string_lossy()).is_err());
        assert!(localization_runtime_file(&paths, &external.to_string_lossy()).is_err());
        let traversal = generation.join("tools").join("..").join("..").join("other-runtime").join("tool.exe");
        assert!(localization_runtime_file(&paths, &traversal.to_string_lossy()).is_err());
        assert!(localization_runtime_file(&paths, &generation.join("tools").to_string_lossy()).is_err());
        // Profile-owned files never widen to the runtime generation.
        assert!(localization_profile_file(&paths, &tool.to_string_lossy()).is_err());
    }

    #[test]
    fn installed_profile_reads_existing_regular_media_outside_the_profile() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let (paths, _profile, _generation) = installed_fixture(&root);
        let library = root.join("library");
        fs::create_dir(&library).unwrap();
        let media = library.join("episode.mkv");
        fs::write(&media, b"fixture").unwrap();
        assert_eq!(localization_media_input(&paths, &media.to_string_lossy()).unwrap(), media);
        assert!(localization_media_input(&paths, &library.join("missing.mkv").to_string_lossy()).is_err());
        assert!(localization_media_input(&paths, &library.to_string_lossy()).is_err());
        assert!(localization_media_input(&paths, "episode.mkv").is_err());
        // Derived outputs and subtitle tracks stay inside the profile.
        assert!(localization_profile_file(&paths, &media.to_string_lossy()).is_err());
    }

    #[test]
    fn proof_copy_with_its_runtime_inside_the_profile_stays_isolated() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let profile = root.join("copy");
        let generation = profile.join("installed_local_app_data").join("runtime")
            .join("generations").join("test-runtime");
        fs::create_dir_all(&generation).unwrap();
        let paths = AppPaths::managed_for_test(profile.clone(), generation.clone());
        assert!(self_contained_profile(&paths));
        let tool = generation.join("tool.exe");
        let external = root.join("external.mkv");
        fs::write(&tool, b"tool").unwrap();
        fs::write(&external, b"fixture").unwrap();
        assert!(localization_runtime_file(&paths, &tool.to_string_lossy()).is_ok());
        assert!(localization_media_input(&paths, &external.to_string_lossy()).is_err());
        assert!(localization_runtime_file(&paths, &external.to_string_lossy()).is_err());
    }

    #[test]
    fn batch_on_import_rules_map_to_the_stages_the_sqlite_import_queues() {
        let rules = |asr, translate, separate, diarize, dub| config::BatchOnImportRules {
            auto_asr: asr, auto_translate: translate, auto_separate: separate,
            auto_diarize: diarize, auto_dub_preview: dub,
        };
        let plan = |run_output_mode, standalone_separation, standalone_asr, source_diarization_skipped| {
            Some(ImportAutomation { run_output_mode, standalone_separation, standalone_asr, source_diarization_skipped })
        };
        assert_eq!(import_automation(&rules(false, false, false, false, false)), None);
        // Every rule on, and the dub preview alone, are one dub run that owns all of its stages.
        assert_eq!(import_automation(&rules(true, true, true, true, true)), plan(Some("dub"), false, false, false));
        assert_eq!(import_automation(&rules(false, false, false, false, true)), plan(Some("dub"), false, false, false));
        // Translation needs transcription first: a subtitles run, with or without the ASR rule.
        assert_eq!(import_automation(&rules(false, true, false, false, false)), plan(Some("subtitles"), false, false, false));
        assert_eq!(import_automation(&rules(true, true, true, false, false)), plan(Some("subtitles"), true, false, false));
        assert_eq!(import_automation(&rules(true, false, false, false, false)), plan(None, false, true, false));
        assert_eq!(import_automation(&rules(false, false, true, false, false)), plan(None, true, false, false));
        // Speaker detection still needs the transcript, but has no stage outside a dub run.
        assert_eq!(import_automation(&rules(false, false, false, true, false)), plan(None, false, true, true));
        assert_eq!(import_automation(&rules(false, true, false, true, false)), plan(Some("subtitles"), false, false, true));

        let request = import_run_request("item-1", "dub");
        assert_eq!(request.item_id, "item-1");
        assert_eq!(request.output_mode.as_deref(), Some("dub"));
        assert_eq!(request.separation_backend.as_deref(), Some("spleeter"));
        assert_eq!(request.asr_lang, None);
        assert!(!request.queue_qc && !request.queue_export_pack);
        assert!(request.speaker_count.mode.is_none() && request.speaker_count.exact_speakers.is_none());
    }

    #[test]
    fn missing_committed_preview_is_not_canonical_absence() {
        let row: StoredHomeRow = serde_json::from_value(json!({
            "item_id":"legacy", "tracks":[], "recent_jobs":[], "active":true,
        })).unwrap();
        assert!(matches!(row.into_home_row().preview, DesktopLocalizationPreview::LineageFailure(_)));
    }
}
