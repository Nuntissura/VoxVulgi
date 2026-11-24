//! `voice_benchmark_generate` for the SurrealDB desktop: `voice_benchmarks::
//! generate_voice_benchmark_report` with the subtitle track, speaker settings and preview
//! readiness read from the store. Candidates are the same `tts_preview` manifests the SQLite
//! report scans, plus the voice renders the native dub stage records as `render` artifacts (the
//! SurrealDB location of voice-preserving dub output). The report files are written to the same
//! `derived/items/<item>/voice_benchmark` paths, so `voice_benchmark_load` and history read them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::jobs;
use crate::paths::AppPaths;
use crate::surreal_desktop_dub::DesktopDubArtifact;
use crate::surreal_desktop_localization::{identifier_binding, localization_profile_file};
use crate::surreal_trial::SurrealTrial;
use crate::voice_benchmarks::{self as bench, ManifestCandidateSpec, TtsManifestMeta, VoiceBenchmarkReport};
use crate::{EngineError, Result};

const ARTIFACTS: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE dub_artifact FROM job WHERE item_id=$item_id AND status='succeeded'
    AND dub_artifact.kind IN ['render', 'mix', 'mux', 'export_pack']
    ORDER BY finished_at_ms DESC, created_at_ms DESC LIMIT 200;
"#;

impl SurrealTrial {
    pub fn desktop_voice_benchmark_generate(
        &self, paths: &AppPaths, item_id: &str, track_id: &str, goal: Option<&str>,
    ) -> std::result::Result<VoiceBenchmarkReport, String> {
        self.voice_benchmark_generate(paths, item_id, track_id, goal).map_err(|error| error.to_string())
    }

    fn voice_benchmark_generate(
        &self, paths: &AppPaths, item_id: &str, track_id: &str, goal: Option<&str>,
    ) -> Result<VoiceBenchmarkReport> {
        crate::surreal_desktop_asr::safe_item_directory_name(item_id)?;
        let track = self.desktop_localization_track(track_id).map_err(EngineError::InstallFailed)?
            .ok_or_else(|| EngineError::InstallFailed(format!("subtitle track not found: {track_id}")))?;
        if track.item_id != item_id {
            return Err(EngineError::InstallFailed(format!(
                "voice benchmark item_id mismatch: params.item_id={item_id} track.item_id={}", track.item_id
            )));
        }
        let doc = self.desktop_localization_load_track(paths, track_id).map_err(EngineError::InstallFailed)?;
        let goal = bench::normalize_goal(goal);
        let settings = self.desktop_localization_speakers(item_id).map_err(EngineError::InstallFailed)?;
        let artifacts: Vec<DesktopDubArtifact> = self.localization_query(ARTIFACTS, identifier_binding(item_id))
            .map_err(EngineError::InstallFailed)?;
        let item_dir = paths.derived_item_dir(item_id);
        let mut specs = native_candidates(paths, &artifacts, track_id)?;
        let native_ids: HashSet<String> = specs.iter().map(|spec| spec.candidate_id.clone()).collect();
        specs.extend(file_candidates(paths, &item_dir, track_id, &artifacts)?.into_iter()
            .filter(|spec| !native_ids.contains(&spec.candidate_id)));
        specs.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        if specs.is_empty() {
            return Err(EngineError::InstallFailed(
                "no voice benchmark candidates found; render at least one TTS or voice-preserving output first".to_string(),
            ));
        }
        let temp_root = item_dir.join("voice_benchmark").join(format!("tmp_{}", bench::now_ms()));
        std::fs::create_dir_all(&temp_root)?;
        let mut candidates = Vec::new();
        for spec in specs {
            let candidate_dir = temp_root.join(bench::sanitize_benchmark_path_component(&spec.candidate_id));
            std::fs::create_dir_all(&candidate_dir)?;
            let (voice_report, voice_issues) =
                jobs::collect_voice_qc_with_settings(paths, &settings, &spec.segments, &candidate_dir)?;
            candidates.push(bench::summarize_candidate(&doc, spec, voice_report, voice_issues));
        }
        let _ = std::fs::remove_dir_all(&temp_root);
        bench::rank_candidates(&mut candidates, &goal);
        let (json_path, markdown_path) = bench::benchmark_report_paths(paths, item_id, track_id, &goal);
        if let Some(parent) = json_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let report = VoiceBenchmarkReport {
            schema_version: 1,
            generated_at_ms: bench::now_ms(),
            item_id: item_id.to_string(),
            track_id: track_id.to_string(),
            goal,
            recommended_candidate_id: candidates.first().map(|value| value.candidate_id.clone()),
            candidate_count: candidates.len(),
            summary: bench::build_report_summary(&candidates),
            json_path: json_path.to_string_lossy().to_string(),
            markdown_path: markdown_path.to_string_lossy().to_string(),
            candidates,
        };
        let json = serde_json::to_string_pretty(&report)?;
        let markdown = bench::render_markdown(&report);
        std::fs::write(&json_path, format!("{json}\n"))?;
        std::fs::write(&markdown_path, &markdown)?;
        bench::archive_benchmark_snapshot(paths, &report, &json, &markdown)?;
        Ok(report)
    }
}

fn variant_of(artifact: &DesktopDubArtifact) -> Option<String> {
    Some(artifact.variant_key.clone()).filter(|key| !key.is_empty())
}

/// Committed mix / mux / export artifacts that make a variant final-mix or export ready.
fn native_ready(artifacts: &[DesktopDubArtifact], kind: &str, variant: Option<&str>) -> bool {
    artifacts.iter().any(|artifact| artifact.kind == kind
        && (kind == "export_pack" || variant_of(artifact).as_deref() == variant)
        && Path::new(&artifact.path).is_file())
}

fn native_candidates(
    paths: &AppPaths, artifacts: &[DesktopDubArtifact], track_id: &str,
) -> Result<Vec<ManifestCandidateSpec>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for artifact in artifacts.iter().filter(|artifact| artifact.kind == "render") {
        if artifact.source_track_id.as_deref() != Some(track_id) {
            continue;
        }
        let backend_id = artifact.backend.clone().unwrap_or_else(|| "openvoice_v2".to_string());
        let variant = variant_of(artifact);
        if !seen.insert((backend_id.clone(), variant.clone())) {
            continue;
        }
        let Ok(manifest_path) = localization_profile_file(paths, &artifact.path) else { continue };
        let Some(meta) = load_meta(&manifest_path, track_id) else { continue };
        let converted_ratio = artifact.files.iter().find(|file| file.kind == "voice_report")
            .and_then(|file| voice_report_ratio(Path::new(&file.path)));
        let mux_ready = native_ready(artifacts, "mux", variant.as_deref());
        let mix_ready = native_ready(artifacts, "mix", variant.as_deref()) || mux_ready;
        out.push(spec(paths, &backend_id, variant, manifest_path, meta, converted_ratio, mix_ready,
            native_ready(artifacts, "export_pack", None)));
    }
    Ok(out)
}

/// SQLite `discover_manifest_candidates`: every `tts_preview/<backend>[/variants/<label>]` manifest.
fn file_candidates(
    paths: &AppPaths, item_dir: &Path, track_id: &str, artifacts: &[DesktopDubArtifact],
) -> Result<Vec<ManifestCandidateSpec>> {
    let tts_root = item_dir.join("tts_preview");
    let mut out = Vec::new();
    if !tts_root.exists() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(&tts_root)?.flatten() {
        let backend_dir = entry.path();
        let Some(backend_name) = backend_dir.file_name().and_then(|value| value.to_str()).map(str::to_owned) else {
            continue;
        };
        if !backend_dir.is_dir() {
            continue;
        }
        let mut labels = vec![None];
        if let Ok(variants) = std::fs::read_dir(backend_dir.join("variants")) {
            labels.extend(variants.flatten().filter(|entry| entry.path().is_dir())
                .filter_map(|entry| entry.file_name().to_str().map(|label| Some(label.to_owned()))));
        }
        for label in labels {
            let manifest_path = bench::manifest_path(item_dir, &backend_name, label.as_deref());
            let Some(meta) = load_meta(&manifest_path, track_id) else { continue };
            let backend_id = meta.backend.as_deref().map(str::trim).filter(|value| !value.is_empty())
                .unwrap_or(&backend_name).to_string();
            let variant = bench::normalize_variant_label(label.as_deref());
            let variant_dir = bench::tts_variant_dir(item_dir, &backend_name, variant.as_deref());
            let dub_dir = bench::dub_variant_dir(item_dir, variant.as_deref());
            let variant_key = jobs::normalize_variant_label(variant.as_deref());
            let mux_ready = native_ready(artifacts, "mux", variant_key.as_deref())
                || dub_dir.join("mux_dub_preview_v1.mkv").is_file()
                || dub_dir.join("mux_dub_preview_v1.mp4").is_file();
            let final_mix_ready = dub_dir.join("mix_dub_preview_v1.wav").exists() || mux_ready;
            let export_pack_ready = match variant.as_deref() {
                Some(label) => item_dir.join("exports").join(format!("export_pack_v1_{label}.zip")).exists(),
                None => item_dir.join("exports").join("export_pack_v1.zip").exists(),
            };
            let converted_ratio = bench::load_voice_preserving_ratio(&variant_dir, variant.as_deref());
            out.push(spec(paths, &backend_id, variant, manifest_path, meta, converted_ratio,
                final_mix_ready, export_pack_ready));
        }
    }
    Ok(out)
}

fn load_meta(manifest_path: &Path, track_id: &str) -> Option<TtsManifestMeta> {
    let meta = serde_json::from_slice::<TtsManifestMeta>(&std::fs::read(manifest_path).ok()?).ok()?;
    let meta_track = meta.track_id.as_deref().map(str::trim).filter(|value| !value.is_empty())?;
    (meta_track == track_id).then_some(meta)
}

fn voice_report_ratio(path: &Path) -> Option<f32> {
    let report: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let count = |key: &str| report[key].as_u64().unwrap_or(0) as usize;
    let total = count("segments_total").max(count("segments_base_ok")).max(count("segments_converted_ok"));
    (total > 0).then(|| (count("segments_converted_ok") as f32 / total as f32).clamp(0.0, 1.0))
}

#[allow(clippy::too_many_arguments)]
fn spec(
    paths: &AppPaths, backend_id: &str, variant: Option<String>, manifest_path: PathBuf, meta: TtsManifestMeta,
    converted_ratio: Option<f32>, final_mix_ready: bool, export_pack_ready: bool,
) -> ManifestCandidateSpec {
    let mut durations_by_index = HashMap::new();
    for segment in meta.segments.iter().filter(|segment| segment.audio_exists) {
        let Some(audio) = segment.audio_path.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(PathBuf::from) else {
            continue;
        };
        if !audio.exists() {
            continue;
        }
        if let Some(ms) = bench::wav_duration_ms_best_effort(&audio) {
            durations_by_index.insert(segment.index, ms);
        } else if let Ok(probe) = crate::ffmpeg::probe(paths, &audio) {
            if let Some(ms) = probe.duration_ms {
                durations_by_index.insert(segment.index, ms);
            }
        }
    }
    let display_name = match variant.as_deref() {
        Some(label) => format!("{} ({label})", bench::backend_display_name(backend_id)),
        None => bench::backend_display_name(backend_id).to_string(),
    };
    ManifestCandidateSpec {
        candidate_id: bench::candidate_id(backend_id, variant.as_deref()),
        display_name,
        backend_id: backend_id.to_string(),
        variant_label: variant,
        manifest_path,
        segments: meta.segments,
        durations_by_index,
        converted_ratio,
        voice_clone_outcome: meta.voice_clone_outcome,
        voice_clone_requested_segments: meta.voice_clone_requested_segments,
        voice_clone_converted_segments: meta.voice_clone_converted_segments,
        voice_clone_fallback_segments: meta.voice_clone_fallback_segments,
        voice_clone_standard_tts_segments: meta.voice_clone_standard_tts_segments,
        final_mix_ready,
        export_pack_ready,
    }
}
