use std::{collections::HashSet, fs};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::jobs::{self, dub_media, dub_render, JobRow, LocalizationPipelineOptions};
use crate::paths::AppPaths;
use crate::surreal_desktop_asr::{attempt_binding, check_canceled, safe_item_directory_name};
use crate::surreal_desktop_localization::{
    identifier_binding, localization_media_input, localization_owned_directory, localization_record_key,
    ordinary_path, profile_root, strip_profile_prefix,
};
use crate::surreal_desktop_localization_run::{enqueue_localization_stage, LocalizationStageContext};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::{cmd, ffmpeg, subtitle_tracks, EngineError, Result};

pub(crate) const DUB_JOB_KIND: &str = "dub_voice_preserving_v1";
pub(crate) const MIX_JOB_KIND: &str = "mix_dub_preview_v1";
pub(crate) const MUX_JOB_KIND: &str = "mux_dub_preview_v1";
pub(crate) const QC_JOB_KIND: &str = "qc_report_v1";
pub(crate) const EXPORT_PACK_JOB_KIND: &str = "export_pack_v1";
pub(crate) const DEMUCS_JOB_KIND: &str = "separate_audio_demucs_v1";
pub(crate) const SPLEETER_JOB_KIND: &str = "separate_audio_spleeter";

const ENQUEUE: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = SELECT * FROM ONLY type::record('library_item', $item_id);
IF $item = NONE OR $item = NULL OR $item.media_path != string::slice($media_path, 1) {
    THROW 'Localization source changed before dubbing stage was queued';
};
FOR $input IN $inputs {
    LET $input_job = SELECT status,item_id,dub_artifact FROM ONLY type::record('job', $input.job_id);
    IF $input_job.status != 'succeeded' OR $input_job.item_id != $item_id OR $input_job.dub_artifact.sha256 != $input.sha256 {
        THROW 'A committed dubbing input changed before queue admission';
    };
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

// WP-0372 (VV-0372-TD-011): `$artifact` arrives with its text guarded and is unguarded first;
// `$artifact_raw` is the same artifact sent as it is, so a publication stored typed before still
// compares equal (VV-0372-TD-005). Run with `with_text`.
const PUBLISH: &str = r#"
BEGIN TRANSACTION;
LET $artifact = $vv_artifact($artifact);
LET $job_key = type::record('job', $id);
LET $job = SELECT * FROM ONLY $job_key;
LET $ticket = SELECT * FROM ONLY type::record('trial_worker_ticket', $id);
IF $job.status = 'running' AND $job.type = $job_type AND $job.attempt_no = $attempt
    AND $job.trial_claim_nonce = $claim_nonce AND $ticket.job_id = $id AND $ticket.attempt_no = $attempt {
    LET $source = SELECT VALUE media_path FROM ONLY type::record('library_item', $job.item_id)
        WHERE media_path = string::slice($media_path, 1) AND (file_status ?? 'available') = 'available';
    LET $bad_inputs = SELECT VALUE job_id FROM $inputs WHERE
        type::record('job', job_id).status != 'succeeded'
        OR type::record('job', job_id).item_id != $job.item_id
        OR type::record('job', job_id).dub_artifact.sha256 != sha256 LIMIT 1;
    LET $bad_tracks = SELECT VALUE key FROM $track_inputs WHERE
        type::record('subtitle_track', key).item_id != $job.item_id
        OR type::record('subtitle_track', key).path != string::slice(path, 1)
        OR type::record('subtitle_track', key).version != version LIMIT 1;
    LET $publication_key = IF $preview != NULL {
        type::record('localization_preview_publication', $preview.generation_key)
    } ELSE { NONE };
    LET $existing = IF $preview != NULL { SELECT * FROM ONLY $publication_key } ELSE { NONE };
    LET $rejection = IF $source = NONE OR $source = NULL {
        'Localization source changed before dubbing stage publication'
    } ELSE IF array::len($bad_inputs) > 0 {
        'A committed dubbing input changed before output publication'
    } ELSE IF array::len($bad_tracks) > 0 {
        'A selected subtitle version changed before dubbing output publication'
    } ELSE IF $existing != NONE AND $existing != NULL AND (
        $existing.phase != 'committed' OR $existing.item_id != $job.item_id
        OR $existing.variant_key NOT IN [$artifact.variant_key, $artifact_raw.variant_key]
        OR $existing.artifact_path NOT IN [$artifact.path, $artifact_raw.path]
        OR $existing.input_fingerprint_sha256 != $preview.input_sha256
        OR $existing.artifact_sha256 != $artifact.sha256 OR $existing.artifact_bytes != $artifact.bytes
    ) {
        'A different preview already owns this immutable generation'
    } ELSE { NONE };
    IF $rejection != NONE {
        UPDATE $job_key SET status='failed', error=$rejection, finished_at_ms=$now,
            trial_claim_nonce=NONE RETURN NONE;
    } ELSE {
        IF $preview != NULL {
            IF $existing = NONE OR $existing = NULL {
                CREATE $publication_key CONTENT {
                    generation_id: $preview.generation_id, item_id: $job.item_id,
                    variant_key: $artifact.variant_key, input_fingerprint_sha256: $preview.input_sha256,
                    input_fingerprint_json: string::slice($preview.input_json, 1),
                    artifact_path: $artifact.path, artifact_bytes: $artifact.bytes,
                    artifact_sha256: $artifact.sha256, staging_path: string::slice($preview.staging_path, 1),
                    source_job_id: $id, phase: 'committed', created_at_ms: $now, updated_at_ms: $now
                } RETURN NONE;
            };
            LET $publication = SELECT source_job_id FROM ONLY $publication_key;
            LET $owner = SELECT created_at_ms FROM ONLY type::record('job', $publication.source_job_id);
            LET $active_key = type::record('localization_preview_active', $preview.active_key);
            LET $active = SELECT * FROM ONLY $active_key;
            IF $active = NONE OR $active = NULL OR $active.source_job_created_at_ms <= $job.created_at_ms {
                UPSERT $active_key CONTENT {
                    item_id: $job.item_id, variant_key: $artifact.variant_key,
                    generation_id: $preview.generation_id, source_job_id: $publication.source_job_id,
                    source_job_created_at_ms: $owner.created_at_ms, updated_at_ms: $now
                } RETURN NONE;
            };
        };
        UPDATE $job_key SET status='succeeded', progress=1.0, error=NULL,
            finished_at_ms=$now, trial_claim_nonce=NONE, dub_artifact=$artifact RETURN NONE;
    };
};
COMMIT TRANSACTION;
"#;

const LATEST_ARTIFACT: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $variant = string::slice($variant, 1);
SELECT VALUE dub_artifact FROM job WHERE item_id=$item_id AND status='succeeded'
    AND dub_artifact.kind=$kind AND dub_artifact.variant_key IN [$variant, $variant_raw]
    AND ($batch = NULL OR batch_id=$batch)
    AND ($track = NULL OR dub_artifact.source_track_id=$track)
    AND ($backend = NULL OR dub_artifact.backend=$backend)
    ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 1;
"#;

const MIX_CANDIDATES: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE dub_artifact FROM job WHERE item_id=$item_id AND status='succeeded'
    AND dub_artifact.kind=$kind AND ($batch = NULL OR batch_id=$batch)
    ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 200;
"#;

const ITEM_ARTIFACTS: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE object::extend(dub_artifact, {
    files: (dub_artifact.files ?? []).filter(|$file| $file.kind IN ['voice_report','speech_stem','timing_report','vocals_stem'])
}) FROM job WHERE item_id=$item_id AND status='succeeded'
    AND dub_artifact.kind IN ['render','background','mix','mux','qc','export_pack']
    ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 80;
"#;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DesktopDubMixOptions {
    pub ducking_strength: Option<f32>,
    pub loudness_target_lufs: Option<f32>,
    pub timing_fit_enabled: Option<bool>,
    pub timing_fit_min_factor: Option<f32>,
    pub timing_fit_max_factor: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DesktopDubMuxOptions {
    pub output_container: Option<String>,
    pub keep_original_audio: Option<bool>,
    pub dubbed_audio_lang: Option<String>,
    pub original_audio_lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DubInput {
    job_id: String,
    sha256: String,
    /// A TTS manifest or separation stem that no SurrealDB job owns: TTS preview output and
    /// SQLite-era renders on disk, which the SQLite mix stage also reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<DubFileInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DubFileInput {
    path: String,
    bytes: u64,
    backend: Option<String>,
    variant_key: String,
    source_track_id: Option<String>,
    voice_clone_outcome: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DubExportInput {
    kind: String,
    input: DubInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DubParams {
    item_id: String,
    source_track_id: Option<String>,
    pipeline: LocalizationPipelineOptions,
    #[serde(flatten)]
    mix: DesktopDubMixOptions,
    #[serde(flatten)]
    mux: DesktopDubMuxOptions,
    render_input: Option<DubInput>,
    background_input: Option<DubInput>,
    mix_input: Option<DubInput>,
    #[serde(default)]
    export_inputs: Vec<DubExportInput>,
}

impl DubParams {
    fn new(item_id: String, pipeline: Option<LocalizationPipelineOptions>) -> Self {
        let pipeline = pipeline.unwrap_or_default();
        Self { item_id, source_track_id:pipeline.source_track_id.clone(), pipeline,
            mix:Default::default(), mux:Default::default(), render_input:None, background_input:None,
            mix_input:None, export_inputs:Vec::new() }
    }

    /// Inputs committed by SurrealDB jobs; file inputs are re-verified by their recorded bytes.
    fn inputs(&self) -> Vec<&DubInput> {
        [self.render_input.as_ref(), self.background_input.as_ref(), self.mix_input.as_ref()]
            .into_iter().flatten().chain(self.export_inputs.iter().map(|entry| &entry.input))
            .filter(|input| input.file.is_none()).collect()
    }

    fn variant(&self) -> String { dub_media::dub_variant_key(self.pipeline.variant_label.as_deref()) }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopDubArtifactFile {
    pub kind: String,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopDubArtifact {
    pub kind: String,
    pub job_id: String,
    pub attempt_no: i64,
    pub variant_key: String,
    pub source_track_id: Option<String>,
    pub backend: Option<String>,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub files: Vec<DesktopDubArtifactFile>,
    pub voice_clone_outcome: Option<String>,
    pub used_source_audio_fallback: bool,
}

impl DesktopDubArtifact {
    fn input(&self) -> DubInput { DubInput { job_id:self.job_id.clone(), sha256:self.sha256.clone(), file:None } }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DesktopDubMixOutput {
    pub path: String,
    pub bytes: u64,
    pub used_source_audio_fallback: bool,
}

impl DesktopDubMixOutput {
    pub fn validated_path(&self, paths: &AppPaths, item_id: &str) -> Option<PathBuf> {
        validated_artifact_path(paths, item_id, &self.path, self.bytes, "native_dub")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DesktopDubExportOutput {
    path: String,
    bytes: u64,
}

impl DesktopDubExportOutput {
    pub fn validated_path(&self, paths: &AppPaths, item_id: &str) -> Option<PathBuf> {
        validated_artifact_path(paths, item_id, &self.path, self.bytes, "native_dub")
    }
}

pub(crate) struct DesktopDubPublication {
    artifact: DesktopDubArtifact,
    params: DubParams,
    media_path: String,
    tracks: Vec<subtitle_tracks::SubtitleTrackRow>,
    preview: Option<dub_media::IsolatedMuxResult>,
}

impl SurrealTrial {
    pub(crate) fn desktop_enqueue_dub_voice_preserving_v1(
        &self, paths: &AppPaths, item_id: String, source_track_id: String,
        pipeline: Option<LocalizationPipelineOptions>, context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        self.exact_dub_track(paths, &item_id, &source_track_id).map_err(|e| e.to_string())?;
        let mut params = DubParams::new(item_id, pipeline);
        params.source_track_id = Some(source_track_id.clone());
        params.pipeline.source_track_id = Some(source_track_id);
        self.enqueue_dub_stage(paths, DUB_JOB_KIND, "dub", params, context)
    }

    pub(crate) fn desktop_enqueue_mix_dub_preview_v1(
        &self, paths: &AppPaths, item_id: String, mix: DesktopDubMixOptions,
        pipeline: Option<LocalizationPipelineOptions>, context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let mut params = DubParams::new(item_id, pipeline);
        let batch = context.map(|ctx| ctx.batch_id.as_str());
        let (render, render_track) = self.mix_render_input(paths, &params, batch)?
            .ok_or("Run voice rendering before mixing the dub")?;
        let background = self.mix_background_input(paths, &params.item_id, batch)?;
        if background.is_none() && dub_media::clean_dub_requested(&params.pipeline) {
            return Err("Clean English dubbing needs a committed separated background before mixing".into());
        }
        params.source_track_id = render_track;
        params.render_input = Some(render);
        params.background_input = background;
        params.mix = mix;
        self.enqueue_dub_stage(paths, MIX_JOB_KIND, "mix", params, context)
    }

    pub(crate) fn desktop_enqueue_mux_dub_preview_v1(
        &self, paths: &AppPaths, item_id: String, mux: DesktopDubMuxOptions,
        pipeline: Option<LocalizationPipelineOptions>, context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let mut params = DubParams::new(item_id, pipeline);
        let batch = context.map(|ctx| ctx.batch_id.as_str());
        let mix = self.latest_dub_artifact(&params.item_id, "mix", &params.variant(), batch,
            params.source_track_id.as_deref(), None)?.ok_or("Mix the dub before muxing the preview")?;
        params.source_track_id = mix.source_track_id.clone();
        params.mix_input = Some(mix.input());
        params.mux = mux;
        self.enqueue_dub_stage(paths, MUX_JOB_KIND, "mux", params, context)
    }

    pub(crate) fn desktop_enqueue_dub_separation(
        &self, paths: &AppPaths, item_id: String, backend: Option<String>,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let backend = backend.as_deref().unwrap_or("demucs");
        let kind = match backend {
            "demucs" => DEMUCS_JOB_KIND,
            "spleeter" => SPLEETER_JOB_KIND,
            _ => return Err("Choose Demucs or Spleeter for local separation".into()),
        };
        self.enqueue_dub_stage(paths, kind, "separation", DubParams::new(item_id, None), context)
    }

    pub(crate) fn desktop_enqueue_localization_qc(
        &self, paths: &AppPaths, item_id: String, track_id: String, variant_label: Option<String>,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        self.exact_dub_track(paths, &item_id, &track_id).map_err(|error| error.to_string())?;
        let mut params = DubParams::new(item_id, None);
        params.pipeline.variant_label = variant_label;
        let batch = context.map(|ctx| ctx.batch_id.as_str());
        params.render_input = self.latest_dub_artifact(&params.item_id, "render", &params.variant(),
            batch, Some(&track_id), None)?.map(|artifact| artifact.input());
        params.source_track_id = Some(track_id);
        self.enqueue_dub_stage(paths, QC_JOB_KIND, "qc", params, context)
    }

    pub(crate) fn desktop_enqueue_localization_export_pack(
        &self, paths: &AppPaths, item_id: String, context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let mut params = DubParams::new(item_id, None);
        params.export_inputs = self.desktop_dub_outputs(paths, &params.item_id)?.into_iter()
            .filter(|artifact| matches!(artifact.kind.as_str(), "background" | "mix" | "mux" | "qc"))
            .map(|artifact| DubExportInput { input: artifact.input(), kind: artifact.kind })
            .collect();
        self.enqueue_dub_stage(paths, EXPORT_PACK_JOB_KIND, "export_pack", params, context)
    }

    fn enqueue_dub_stage(
        &self, paths: &AppPaths, kind: &str, stage: &str, params: DubParams,
        context: Option<&LocalizationStageContext>,
    ) -> std::result::Result<JobRow, String> {
        let item_id = safe_item_directory_name(params.item_id.trim()).map_err(|error| error.to_string())?;
        let media_path = self.desktop_localization_media_path(item_id)?;
        localization_media_input(paths, &media_path)?;
        let id = Uuid::new_v4().to_string();
        let raw_params = serde_json::to_string(&params).map_err(|error| error.to_string())?;
        let mut bindings = identifier_binding(item_id);
        bindings["media_path"] = json!(format!("~{media_path}"));
        bindings["id"] = json!(&id);
        bindings["job_type"] = json!(kind);
        bindings["now"] = json!(now_ms());
        bindings["inputs"] = json!(params.inputs());
        bindings["params"] = json!(format!("~{raw_params}"));
        bindings["logs_path"] = json!(format!("~logs/jobs/{id}.jsonl"));
        enqueue_localization_stage(self, ENQUEUE, bindings, &id, item_id, stage, context)?;
        self.desktop_jobs_by_exact_ids(std::iter::once(id.as_str()))?.pop()
            .ok_or_else(|| "Dubbing job could not be read back after queue admission".into())
    }

    pub fn desktop_dub_artifact(
        &self, item_id: &str, kind: &str, variant_label: Option<&str>,
    ) -> std::result::Result<Option<DesktopDubArtifact>, String> {
        self.latest_dub_artifact(item_id, kind, &dub_media::dub_variant_key(variant_label), None, None, None)
    }

    pub fn desktop_dub_outputs(
        &self, paths: &AppPaths, item_id: &str,
    ) -> std::result::Result<Vec<DesktopDubArtifact>, String> {
        let item_id = safe_item_directory_name(item_id.trim()).map_err(|error| error.to_string())?;
        let artifacts: Vec<DesktopDubArtifact> = self.localization_query(ITEM_ARTIFACTS, identifier_binding(item_id))?;
        let mut seen = HashSet::new();
        Ok(artifacts.into_iter().filter_map(|mut artifact| {
            let backend = matches!(artifact.kind.as_str(), "background" | "render")
                .then(|| artifact.backend.clone()).flatten();
            let track = (artifact.kind == "qc").then(|| artifact.source_track_id.clone()).flatten();
            if !seen.insert((artifact.kind.clone(), artifact.variant_key.clone(), backend, track)) {
                return None;
            }
            let subdirectory = if artifact.kind == "mux" { "dub_preview" } else { "native_dub" };
            artifact.path = validated_artifact_path(paths, item_id, &artifact.path, artifact.bytes, subdirectory)?
                .to_string_lossy().into_owned();
            artifact.files.retain_mut(|file| {
                let Some(path) = validated_artifact_path(paths, item_id, &file.path, file.bytes, subdirectory) else {
                    return false;
                };
                file.path = path.to_string_lossy().into_owned();
                true
            });
            Some(artifact)
        }).collect())
    }

    fn latest_dub_artifact(
        &self, item_id: &str, kind: &str, variant: &str, batch: Option<&str>,
        track: Option<&str>, backend: Option<&str>,
    ) -> std::result::Result<Option<DesktopDubArtifact>, String> {
        let mut bindings = identifier_binding(item_id);
        bindings["kind"] = json!(kind);
        bindings["variant"] = json!(format!("~{variant}"));
        bindings["variant_raw"] = json!(variant);
        bindings["batch"] = json!(batch);
        bindings["track"] = json!(track);
        bindings["backend"] = json!(backend);
        let mut rows: Vec<DesktopDubArtifact> = self.localization_query(LATEST_ARTIFACT, bindings)?;
        Ok(rows.pop())
    }

    fn exact_dub_track(
        &self, paths: &AppPaths, item_id: &str, track_id: &str,
    ) -> Result<(subtitle_tracks::SubtitleTrackRow, PathBuf)> {
        let track = self.desktop_localization_track(track_id).map_err(EngineError::InstallFailed)?
            .filter(|track| track.item_id == item_id)
            .ok_or_else(|| EngineError::InstallFailed("The selected subtitle track does not belong to this item".into()))?;
        let path = dub_render::owned_file(paths, Path::new(&track.path))?;
        Ok((track, path))
    }

    fn exact_dub_artifact(
        &self, paths: &AppPaths, item_id: &str, input: Option<&DubInput>, kind: &str,
    ) -> Result<DesktopDubArtifact> {
        let input = input.ok_or_else(|| EngineError::InstallFailed(format!("Missing committed {kind} input")))?;
        if let Some(file) = &input.file {
            verify_output_file(paths, &file.path, file.bytes, &input.sha256)?;
            return Ok(DesktopDubArtifact {
                kind:kind.into(), job_id:String::new(), attempt_no:0, variant_key:file.variant_key.clone(),
                source_track_id:file.source_track_id.clone(), backend:file.backend.clone(), path:file.path.clone(),
                bytes:file.bytes, sha256:input.sha256.clone(), files:Vec::new(),
                voice_clone_outcome:file.voice_clone_outcome.clone(), used_source_audio_fallback:false,
            });
        }
        let mut bindings = identifier_binding(item_id);
        bindings["id"] = json!(&input.job_id);
        let artifact: Option<DesktopDubArtifact> = self.localization_query(r#"
            LET $item = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
            LET $job = SELECT item_id,status,dub_artifact FROM ONLY type::record('job', $id);
            RETURN IF $job.item_id=$item AND $job.status='succeeded' { $job.dub_artifact } ELSE { NONE };
        "#, bindings).map_err(EngineError::InstallFailed)?;
        let artifact = artifact.filter(|artifact| artifact.kind == kind && artifact.sha256 == input.sha256)
            .ok_or_else(|| EngineError::InstallFailed(format!("The committed {kind} input changed")))?;
        verify_output_file(paths, &artifact.path, artifact.bytes, &artifact.sha256)?;
        for file in &artifact.files { verify_output_file(paths, &file.path, file.bytes, &file.sha256)?; }
        Ok(artifact)
    }

    /// SQLite `select_tts_manifest_candidate`: every rendered TTS manifest for the item (SurrealDB
    /// renders, TTS preview output and SQLite-era renders on disk), filtered by the requested track
    /// and variant and scored by variant match plus the preferred backend (the pipeline's, else the
    /// voice plan's) or the backend priority. A Localization run reads only its own renders.
    fn mix_render_input(
        &self, paths: &AppPaths, params: &DubParams, batch: Option<&str>,
    ) -> std::result::Result<Option<(DubInput, Option<String>)>, String> {
        struct Candidate { input: DubInput, track: Option<String>, backend: String, variant: Option<String>, path: String }
        let requested_variant = jobs::normalize_variant_label(params.pipeline.variant_label.as_deref());
        let requested_track = params.source_track_id.as_deref().map(str::trim).filter(|track| !track.is_empty());
        let preferred = params.pipeline.tts_backend_id.as_deref().map(str::trim).filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| self.desktop_localization_voice_plan(&params.item_id).ok().flatten()
                .and_then(|plan| plan.preferred_backend_id).filter(|value| !value.trim().is_empty()))
            .map(|value| jobs::canonical_tts_backend_id(&value));
        let mut candidates: Vec<Candidate> = Vec::new();
        let mut seen = HashSet::new();
        for artifact in self.mix_item_artifacts(&params.item_id, "render", batch)? {
            let track = artifact.source_track_id.clone().filter(|track| !track.trim().is_empty());
            if requested_track.is_some() && track.as_deref() != requested_track { continue; }
            let backend = jobs::canonical_tts_backend_id(artifact.backend.as_deref().unwrap_or(""));
            let variant = Some(artifact.variant_key.clone()).filter(|key| !key.is_empty());
            // One current render per backend and variant, like the SQLite manifest file.
            if !seen.insert((backend.clone(), variant.clone())) { continue; }
            candidates.push(Candidate { input: artifact.input(), track, backend, variant, path: artifact.path.clone() });
        }
        if batch.is_none() {
            let committed: HashSet<String> = candidates.iter().map(|candidate| comparable_path(&candidate.path)).collect();
            for file in file_render_manifests(paths, &params.item_id) {
                if committed.contains(&comparable_path(&file.path)) { continue; }
                if requested_track.is_some() && file.source_track_id.as_deref() != requested_track { continue; }
                let backend = file.backend.clone().unwrap_or_default();
                let variant = Some(file.variant_key.clone()).filter(|key| !key.is_empty());
                // A SurrealDB render of the same backend and variant is newer than the file.
                if !seen.insert((backend.clone(), variant.clone())) { continue; }
                let Ok(identity) = file_identity("render", Path::new(&file.path)) else { continue };
                let track = file.source_track_id.clone();
                let path = file.path.clone();
                candidates.push(Candidate {
                    input: DubInput { job_id: String::new(), sha256: identity.sha256,
                        file: Some(DubFileInput { bytes: identity.bytes, ..file }) },
                    track, backend, variant, path,
                });
            }
        }
        let mut best: Option<(i32, Candidate)> = None;
        for candidate in candidates {
            if requested_variant.is_some() && candidate.variant.is_some() && candidate.variant != requested_variant { continue; }
            let mut score = match (&requested_variant, &candidate.variant) {
                (Some(_), Some(_)) => 200,
                (Some(_), None) => 60,
                (None, None) => 120,
                (None, Some(_)) => 20,
            };
            score += match preferred.as_deref() {
                Some(preferred) if candidate.backend == preferred => 1000,
                Some(_) => -100,
                None => jobs::tts_backend_priority(&candidate.backend),
            };
            match &best {
                Some((best_score, best_candidate)) if *best_score > score
                    || (*best_score == score && best_candidate.path <= candidate.path) => {}
                _ => best = Some((score, candidate)),
            }
        }
        Ok(best.map(|(_, candidate)| (candidate.input, candidate.track)))
    }

    /// SQLite `mix_background_audio_source`: a Demucs background before a Spleeter one (the
    /// SurrealDB separation, else the SQLite-era stem on disk), else the source audio.
    fn mix_background_input(
        &self, paths: &AppPaths, item_id: &str, batch: Option<&str>,
    ) -> std::result::Result<Option<DubInput>, String> {
        let artifacts = self.mix_item_artifacts(item_id, "background", batch)?;
        for (backend, legacy) in [("demucs", "demucs_two_stems_v1"), ("spleeter", "spleeter_2stems")] {
            if let Some(artifact) = artifacts.iter().find(|artifact| artifact.backend.as_deref() == Some(backend)) {
                return Ok(Some(artifact.input()));
            }
            if batch.is_some() { continue; }
            let path = paths.derived_item_dir(item_id).join("separation").join(legacy).join("background.wav");
            if !path.exists() { continue; }
            let path = dub_render::owned_file(paths, &path).map_err(|error| error.to_string())?;
            let identity = file_identity("background", &path).map_err(|error| error.to_string())?;
            return Ok(Some(DubInput { job_id: String::new(), sha256: identity.sha256, file: Some(DubFileInput {
                path: identity.path, bytes: identity.bytes, backend: Some(backend.into()), variant_key: String::new(),
                source_track_id: None, voice_clone_outcome: None,
            }) }));
        }
        Ok(None)
    }

    fn mix_item_artifacts(
        &self, item_id: &str, kind: &str, batch: Option<&str>,
    ) -> std::result::Result<Vec<DesktopDubArtifact>, String> {
        let mut bindings = identifier_binding(item_id);
        bindings["kind"] = json!(kind);
        bindings["batch"] = json!(batch);
        self.localization_query(MIX_CANDIDATES, bindings)
    }

    pub(crate) fn prepare_desktop_dub(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &impl Fn() -> bool,
    ) -> Result<DesktopDubPublication> {
        let params: DubParams = serde_json::from_value(work.params.clone())?;
        let item_id = safe_item_directory_name(&params.item_id)?;
        let media_path = self.desktop_localization_media_path(item_id).map_err(EngineError::InstallFailed)?;
        let source = localization_media_input(paths, &media_path).map_err(EngineError::InstallFailed)?;
        let parent = localization_owned_directory(paths, &["derived", "items", item_id, "native_dub"])
            .map_err(EngineError::InstallFailed)?;
        let directory = parent.join(Uuid::new_v4().to_string());
        fs::create_dir(&directory)?;
        self.desktop_localization_job_progress(work, 0.12)?;
        check_canceled(canceled)?;

        let mut tracks = Vec::new();
        let mut preview = None;
        let mut files = Vec::new();
        let mut clone_outcome = None;
        let mut fallback = false;
        let (kind, path, backend) = match work.kind.as_str() {
            DUB_JOB_KIND => {
                let track_id = params.source_track_id.as_deref().ok_or_else(|| EngineError::InstallFailed("Missing subtitle input for dubbing".into()))?;
                let (track, input) = self.exact_dub_track(paths, item_id, track_id)?;
                let document = subtitle_tracks::load_document_from_path(&input)?;
                let settings = self.desktop_localization_speakers(item_id).map_err(EngineError::InstallFailed)?;
                let plan = self.desktop_localization_voice_plan(item_id).map_err(EngineError::InstallFailed)?;
                let rendered = dub_render::render_isolated_voice(paths, dub_render::IsolatedVoiceRender {
                    item_id, track_id, document:&document, settings, plan, pipeline:&params.pipeline,
                    directory:&directory,
                }, canceled)?;
                let backend = rendered.manifest["backend"].as_str().map(ToOwned::to_owned);
                clone_outcome = rendered.manifest["voice_clone_outcome"].as_str().map(ToOwned::to_owned);
                for segment in rendered.manifest["segments"].as_array().into_iter().flatten() {
                    check_canceled(canceled)?;
                    if let Some(path) = segment["audio_path"].as_str() {
                        files.push(file_identity("voice_segment", Path::new(path))?);
                    }
                }
                files.push(file_identity("voice_report", &directory.join("voice_render_report.json"))?);
                tracks.push(track);
                ("render", rendered.manifest_path, backend)
            }
            MIX_JOB_KIND => {
                let render = self.exact_dub_artifact(paths, item_id, params.render_input.as_ref(), "render")?;
                clone_outcome = render.voice_clone_outcome.clone();
                let background = if params.background_input.is_some() {
                    let background = self.exact_dub_artifact(paths, item_id, params.background_input.as_ref(), "background")?;
                    PathBuf::from(background.path)
                } else {
                    if dub_media::clean_dub_requested(&params.pipeline) {
                        return Err(EngineError::InstallFailed("A clean English dub requires a separated background".into()));
                    }
                    fallback = true;
                    source.clone()
                };
                let result = dub_media::render_isolated_mix(paths, &directory, Path::new(&render.path),
                    &background, &params.mix, canceled)?;
                files.push(file_identity("speech_stem", &result.speech)?);
                files.push(file_identity("timing_report", &result.timing)?);
                ("mix", result.mixed, render.backend)
            }
            MUX_JOB_KIND => {
                let mix = self.exact_dub_artifact(paths, item_id, params.mix_input.as_ref(), "mix")?;
                clone_outcome = mix.voice_clone_outcome.clone();
                fallback = mix.used_source_audio_fallback;
                let available = self.desktop_localization_tracks(item_id).map_err(EngineError::InstallFailed)?;
                for kind in ["translated", "source"] {
                    let selected = available.iter().find(|track| {
                        track.kind == kind && Some(track.id.as_str()) == mix.source_track_id.as_deref()
                    }).or_else(|| available.iter().filter(|track| track.kind == kind)
                        .max_by_key(|track| (track.version, &track.id)));
                    tracks.extend(selected.cloned());
                }
                let variant = params.variant();
                let mut parts = vec!["derived", "items", item_id, "dub_preview"];
                if !variant.is_empty() { parts.extend(["alternates", &variant]); }
                let output = localization_owned_directory(paths, &parts).map_err(EngineError::InstallFailed)?;
                let result = dub_media::render_isolated_mux(paths, dub_media::IsolatedMux {
                    item_id, variant:&variant, source:&source, mixed:Path::new(&mix.path), directory:&directory,
                    destination_directory:&output, tracks:&tracks, options:&params.mux,
                    clone_outcome:clone_outcome.as_deref(),
                }, canceled)?;
                let path = result.path.clone();
                preview = Some(result);
                ("mux", path, mix.backend)
            }
            QC_JOB_KIND => {
                let track_id = params.source_track_id.as_deref()
                    .ok_or_else(|| EngineError::InstallFailed("Missing subtitle input for quality report".into()))?;
                let (track, input) = self.exact_dub_track(paths, item_id, track_id)?;
                let document = subtitle_tracks::load_document_from_path(&input)?;
                let mut settings = self.desktop_localization_speakers(item_id).map_err(EngineError::InstallFailed)?;
                for setting in &mut settings {
                    for path in &mut setting.tts_voice_profile_paths {
                        *path = dub_render::owned_file(paths, Path::new(path))?.to_string_lossy().into_owned();
                    }
                }
                let render = params.render_input.as_ref().map(|_| {
                    self.exact_dub_artifact(paths, item_id, params.render_input.as_ref(), "render")
                }).transpose()?;
                let manifest_path = render.as_ref().map(|artifact| Path::new(&artifact.path));
                let manifest = manifest_path.map(|path| jobs::load_isolated_qc_manifest(paths, path)).transpose()?;
                let variant = params.variant();
                let report = jobs::build_localization_qc_report(paths, jobs::LocalizationQcInput {
                    item_id, track_id, document: &document, variant_label: (!variant.is_empty()).then_some(variant.as_str()),
                    manifest: manifest_path.zip(manifest.as_ref()), speaker_settings: &settings,
                    temp_dir: &directory.join("qc_analysis"),
                }, || {
                    check_canceled(canceled)?;
                    self.desktop_localization_job_progress(work, 0.65)
                })?;
                let output = directory.join("quality_report.json");
                crate::persistence::atomic_write_text(&output, &serde_json::to_string_pretty(&report)?)?;
                tracks.push(track);
                ("qc", output, report.tts_backend)
            }
            EXPORT_PACK_JOB_KIND => {
                let inputs = params.export_inputs.iter().map(|entry| {
                    self.exact_dub_artifact(paths, item_id, Some(&entry.input), &entry.kind)
                }).collect::<Result<Vec<_>>>()?;
                let (output, included_tracks) = super::surreal_desktop_export::write_dub_export_pack(
                    self, paths, item_id, &inputs, &directory, canceled,
                )?;
                tracks.extend(included_tracks);
                ("export_pack", output, None)
            }
            DEMUCS_JOB_KIND | SPLEETER_JOB_KIND => {
                let backend = if work.kind == DEMUCS_JOB_KIND { "demucs" } else { "spleeter" };
                let (background, vocals) = separate_isolated(paths, &directory, &source, backend, canceled)?;
                files.push(file_identity("vocals_stem", &vocals)?);
                ("background", background, Some(backend.to_owned()))
            }
            _ => return Err(EngineError::InstallFailed("Unsupported local dubbing stage".into())),
        };
        check_canceled(canceled)?;
        let (path, bytes, sha256) = if let Some(preview) = &preview {
            (preview.path.to_string_lossy().into_owned(), preview.bytes, preview.sha256.clone())
        } else {
            let identity = file_identity(kind, &path)?;
            (identity.path, identity.bytes, identity.sha256)
        };
        let artifact = DesktopDubArtifact {
            kind:kind.into(), job_id:work.id.clone(), attempt_no:work.attempt,
            variant_key:params.variant(), source_track_id:params.source_track_id.clone(), backend,
            path, bytes, sha256, files, voice_clone_outcome:clone_outcome,
            used_source_audio_fallback:fallback,
        };
        Ok(DesktopDubPublication { artifact, params, media_path, tracks, preview })
    }

    pub(crate) fn finish_desktop_dub(
        &self, work: &TrialWork, result: &DesktopDubPublication,
    ) -> std::result::Result<(), String> {
        let mut bindings = attempt_binding(work);
        bindings["job_type"] = json!(&work.kind);
        bindings["now"] = json!(now_ms());
        bindings["artifact_raw"] = json!(&result.artifact);
        bindings["artifact"] = json!(&result.artifact);
        crate::surreal_store_text::guard_artifact(&mut bindings["artifact"]);
        bindings["media_path"] = json!(format!("~{}", result.media_path));
        bindings["inputs"] = json!(result.params.inputs());
        let mut tracks = Vec::new();
        for track in &result.tracks {
            tracks.push(json!({ "key":localization_record_key(&[&track.id])?,
                "path":format!("~{}", track.path), "version":track.version }));
        }
        bindings["track_inputs"] = json!(tracks);
        bindings["preview"] = if let Some(preview) = &result.preview {
            json!({ "generation_key":localization_record_key(&[&preview.generation_id])?,
                "active_key":localization_record_key(&[&result.params.item_id, &result.artifact.variant_key])?,
                "generation_id":preview.generation_id, "input_sha256":preview.input_sha256,
                "input_json":format!("~{}", preview.input_json), "staging_path":format!("~{}", preview.staging_path.to_string_lossy()) })
        } else { Value::Null };
        let _writer = self.lock_trial_work()?;
        self.query(&crate::surreal_store_text::with_text(PUBLISH), bindings)?;
        Ok(())
    }
}

fn comparable_path(path: &str) -> String {
    ordinary_path(Path::new(path)).to_string_lossy().to_lowercase()
}

/// SQLite `list_tts_manifest_candidate_refs` + `load_tts_manifest_candidate`: every
/// `tts_preview/<backend>[/variants/<label>]/manifest.json` of the item.
fn file_render_manifests(paths: &AppPaths, item_id: &str) -> Vec<DubFileInput> {
    #[derive(Deserialize)]
    struct Meta {
        #[serde(default)]
        backend: Option<String>,
        #[serde(default)]
        item_id: Option<String>,
        #[serde(default)]
        track_id: Option<String>,
        #[serde(default)]
        voice_clone_outcome: Option<Value>,
    }
    let root = paths.derived_item_dir(item_id).join("tts_preview");
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&root) else { return out };
    for entry in entries.flatten() {
        let backend_dir = entry.path();
        let Some(backend_name) = backend_dir.file_name().and_then(|name| name.to_str()).map(str::to_owned) else { continue };
        if !backend_dir.is_dir() { continue; }
        let mut manifests = vec![(None, backend_dir.join("manifest.json"))];
        if let Ok(variants) = fs::read_dir(backend_dir.join("variants")) {
            for variant in variants.flatten().filter(|entry| entry.path().is_dir()) {
                let Some(label) = variant.file_name().to_str().map(str::to_owned) else { continue };
                manifests.push((jobs::normalize_variant_label(Some(&label)), variant.path().join("manifest.json")));
            }
        }
        for (variant, manifest) in manifests {
            let Ok(path) = dub_render::owned_file(paths, &manifest) else { continue };
            let Ok(bytes) = fs::read(&path) else { continue };
            let Ok(meta) = serde_json::from_slice::<Meta>(&bytes) else { continue };
            if meta.item_id.as_deref().map(str::trim).filter(|value| !value.is_empty()).is_some_and(|value| value != item_id) {
                continue;
            }
            let backend = meta.backend.as_deref().map(str::trim).filter(|value| !value.is_empty())
                .map(jobs::canonical_tts_backend_id).unwrap_or_else(|| jobs::canonical_tts_backend_id(&backend_name));
            out.push(DubFileInput {
                path: path.to_string_lossy().into_owned(), bytes: bytes.len() as u64, backend: Some(backend),
                variant_key: variant.unwrap_or_default(),
                source_track_id: meta.track_id.map(|track| track.trim().to_owned()).filter(|track| !track.is_empty()),
                voice_clone_outcome: meta.voice_clone_outcome.as_ref().and_then(Value::as_str).map(str::to_owned),
            });
        }
    }
    out
}

fn file_identity(kind: &str, path: &Path) -> Result<DesktopDubArtifactFile> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let bytes = std::io::copy(&mut file, &mut hasher)?;
    if bytes == 0 { return Err(EngineError::InstallFailed("A dubbing artifact is empty".into())); }
    Ok(DesktopDubArtifactFile { kind:kind.into(), path:path.to_string_lossy().into_owned(),
        bytes, sha256:hex::encode(hasher.finalize()) })
}

fn verify_output_file(paths: &AppPaths, path: &str, bytes: u64, sha256: &str) -> Result<()> {
    let path = dub_render::owned_file(paths, Path::new(path))?;
    let identity = file_identity("input", &path)?;
    if identity.bytes != bytes || identity.sha256 != sha256 {
        return Err(EngineError::InstallFailed("A committed dubbing artifact no longer matches its recorded bytes".into()));
    }
    Ok(())
}

fn validated_artifact_path(
    paths: &AppPaths, item_id: &str, path: &str, bytes: u64, subdirectory: &str,
) -> Option<PathBuf> {
    let item_id = safe_item_directory_name(item_id).ok()?;
    let root = profile_root(paths).ok()?.join("derived").join("items").join(item_id).join(subdirectory);
    let path = Path::new(path);
    strip_profile_prefix(path, &root)?;
    let path = dub_render::owned_file(paths, path).ok()?;
    (bytes > 0 && fs::metadata(&path).ok()?.len() == bytes).then_some(path)
}

fn separate_isolated(
    paths: &AppPaths, directory: &Path, source: &Path, backend: &str,
    canceled: &impl Fn() -> bool,
) -> Result<(PathBuf, PathBuf)> {
    let python = dub_render::verify_isolated_voice_venv(paths, &paths.python_venv_dir())?;
    let ffmpeg = dub_render::runtime_file(paths, &paths.ffmpeg_bin_path())?;
    dub_render::runtime_file(paths, &paths.ffprobe_bin_path())?;
    let audio = directory.join("source_44k.wav");
    let mut extract = cmd::command(&ffmpeg);
    extract.args(["-nostdin", "-v", "error"]).args(ffmpeg::ISOLATED_IMPORT_INPUT_OPTIONS)
        .arg("-i").arg(source).args(["-map", "0:a:0", "-vn", "-ac", "2", "-ar", "44100", "-c:a", "pcm_s16le"])
        .arg(&audio);
    dub_render::owned_voice_output(&mut extract, "FFmpeg separation input", canceled)?;
    let raw = directory.join("separated");
    fs::create_dir(&raw)?;
    let mut command = cmd::command(python);
    dub_render::isolated_voice_env(paths, directory, &mut command)?;
    let ffmpeg_directory = ffmpeg.parent().ok_or_else(|| EngineError::InstallFailed("Missing isolated FFmpeg directory".into()))?;
    command.env("PATH", ordinary_path(ffmpeg_directory)).env("CUDA_VISIBLE_DEVICES", "-1");
    let (stem_directory, background_name) = if backend == "demucs" {
        let model_dir = dub_render::runtime_directory(paths, &paths.python_models_dir().join("demucs"))?;
        let pin = &crate::pinned_dependency_manifest::manifest().demucs;
        let model = dub_render::runtime_file(paths, &paths.runtime_generation_root().join(&pin.model_relative_path))?;
        crate::models::verify_file(&model, pin.model_file_bytes, &pin.model_sha256_hex)?;
        command.args(["-I", "-B", "-u", "-m", "demucs_infer", "-n", "htdemucs", "-d", "cpu", "--two-stems", "vocals", "-o"])
            .arg(ordinary_path(&raw)).arg(ordinary_path(&audio)).env("TORCH_HOME", ordinary_path(&model_dir));
        (raw.join("htdemucs/source_44k"), "no_vocals.wav")
    } else {
        let models = dub_render::runtime_directory(paths, &paths.python_models_dir().join("spleeter"))?;
        for file in ["checkpoint", "model.data-00000-of-00001", "model.index", "model.meta"] {
            dub_render::runtime_file(paths, &models.join("2stems").join(file))?;
        }
        let script = directory.join("voxvulgi_spleeter_separate.py");
        fs::write(&script, include_str!("../resources/tooling/voxvulgi_spleeter_separate.py"))?;
        command.args(["-I", "-B", "-u"]).arg(ordinary_path(&script)).arg("--input").arg(ordinary_path(&audio))
            .arg("--output").arg(ordinary_path(&raw)).env("MODEL_PATH", ordinary_path(&models));
        (raw.join("source_44k"), "accompaniment.wav")
    };
    dub_render::owned_voice_output(&mut command, backend, canceled)?;
    let background = dub_render::owned_file(paths, &stem_directory.join(background_name))?;
    let vocals = dub_render::owned_file(paths, &stem_directory.join("vocals.wav"))?;
    for path in [&background, &vocals] {
        if ffmpeg::probe_isolated_import(paths, path)?.audio_stream_count == 0 {
            return Err(EngineError::InstallFailed(format!("{backend} produced an unreadable audio stem")));
        }
    }
    let background_path = directory.join("background.wav");
    let vocals_path = directory.join("vocals.wav");
    fs::rename(background, &background_path)?;
    fs::rename(vocals, &vocals_path)?;
    fs::remove_file(audio)?;
    Ok((background_path, vocals_path))
}
