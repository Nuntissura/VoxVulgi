use crate::models::ModelStore;
use crate::paths::AppPaths;
use crate::{
    tools, EngineError, Result,
};
use hound::{SampleFormat, WavReader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

pub(crate) const JOB_TIMEOUT: Duration = Duration::from_secs(90 * 60);

#[derive(Debug, Clone, Deserialize)]
pub struct OfflineLocalizationProofRequest {
    pub media_path: String,
    #[serde(default)]
    pub asr_lang: Option<String>,
    pub proof_run_id: String,
    pub proof_started_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfflineLocalizationProofJob {
    pub id: String,
    pub job_type: String,
    pub status: String,
    pub batch_id: Option<String>,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub input_media_path: Option<String>,
    pub input_media_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfflineLocalizationProofArtifact {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub producer_job_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfflineLocalizationProofSummary {
    pub schema_version: u32,
    pub outcome: String,
    pub generated_at_ms: i64,
    pub proof_run_id: String,
    pub proof_started_at_ms: i64,
    pub proof_batch_ids: Vec<String>,
    pub engine_version: String,
    pub app_base_dir: String,
    pub media_path: String,
    pub media_sha256: String,
    pub item_id: String,
    pub asr_model_id: String,
    pub asr_lang: Option<String>,
    pub first_stage: String,
    pub final_stage: String,
    pub source_track_id: String,
    pub translated_track_id: String,
    pub speaker_keys: Vec<String>,
    pub network_policy: Vec<String>,
    pub required_job_types: Vec<String>,
    pub jobs: Vec<OfflineLocalizationProofJob>,
    pub mux: OfflineLocalizationProofArtifact,
    pub mix: OfflineLocalizationProofArtifact,
    pub export_pack: OfflineLocalizationProofArtifact,
    pub voice_report: OfflineLocalizationProofArtifact,
    pub proof_summary_path: String,
}

pub(crate) struct OfflineEnvironmentGuard {
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl OfflineEnvironmentGuard {
    pub(crate) fn apply() -> Self {
        let values = [
            ("HF_HUB_OFFLINE", "1"),
            ("TRANSFORMERS_OFFLINE", "1"),
            ("HF_DATASETS_OFFLINE", "1"),
            ("PIP_NO_INDEX", "1"),
            ("HTTP_PROXY", "http://127.0.0.1:1"),
            ("HTTPS_PROXY", "http://127.0.0.1:1"),
            ("ALL_PROXY", "http://127.0.0.1:1"),
            ("NO_PROXY", "127.0.0.1,localhost"),
        ];
        let previous = values
            .iter()
            .map(|(name, value)| {
                let old = std::env::var_os(name);
                std::env::set_var(name, value);
                (*name, old)
            })
            .collect();
        Self { previous }
    }
}

impl Drop for OfflineEnvironmentGuard {
    fn drop(&mut self) {
        for (name, value) in self.previous.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) fn artifact(path: &Path, producer_job_id: &str) -> Result<OfflineLocalizationProofArtifact> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(EngineError::InstallFailed(format!(
            "proof artifact is missing or empty: {}",
            path.display()
        )));
    }
    Ok(OfflineLocalizationProofArtifact {
        path: path.to_string_lossy().to_string(),
        bytes: metadata.len(),
        sha256: sha256_file(path)?,
        producer_job_id: producer_job_id.to_string(),
    })
}

pub(crate) fn publish_proof_artifact_atomic<F>(
    source: &Path,
    final_path: &Path,
    proof_run_id: &str,
    producer_job_id: &str,
    validate: F,
) -> Result<OfflineLocalizationProofArtifact>
where
    F: Fn(&Path) -> Result<()>,
{
    if final_path.exists() {
        return Err(EngineError::InstallFailed(format!(
            "proof artifact final already exists: {}",
            final_path.display()
        )));
    }
    let file_name = final_path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            EngineError::InstallFailed("proof artifact name is not Unicode".to_string())
        })?;
    let temp_path = final_path.with_file_name(format!(".{proof_run_id}.{file_name}.tmp"));
    let mut source_file = File::open(source)?;
    let mut temp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;
    std::io::copy(&mut source_file, &mut temp_file)?;
    temp_file.flush()?;
    temp_file.sync_all()?;
    drop(temp_file);
    validate(&temp_path)?;
    let temp_artifact = artifact(&temp_path, producer_job_id)?;
    std::fs::rename(&temp_path, final_path)?;
    OpenOptions::new()
        .write(true)
        .open(final_path)?
        .sync_all()?;
    let final_artifact = artifact(final_path, producer_job_id)?;
    if final_artifact.bytes != temp_artifact.bytes || final_artifact.sha256 != temp_artifact.sha256
    {
        return Err(EngineError::InstallFailed(format!(
            "proof artifact identity changed during atomic publication: {}",
            final_path.display()
        )));
    }
    Ok(final_artifact)
}

pub(crate) fn publish_proof_json_atomic(
    value: &serde_json::Value,
    final_path: &Path,
    proof_run_id: &str,
    producer_job_id: &str,
) -> Result<OfflineLocalizationProofArtifact> {
    if final_path.exists() {
        return Err(EngineError::InstallFailed(format!(
            "proof JSON final already exists: {}",
            final_path.display()
        )));
    }
    let file_name = final_path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| EngineError::InstallFailed("proof JSON name is not Unicode".to_string()))?;
    let temp_path = final_path.with_file_name(format!(".{proof_run_id}.{file_name}.tmp"));
    let mut temp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;
    serde_json::to_writer_pretty(&mut temp_file, value)?;
    temp_file.write_all(b"\n")?;
    temp_file.flush()?;
    temp_file.sync_all()?;
    drop(temp_file);
    validate_proof_json(&temp_path)?;
    let temp_artifact = artifact(&temp_path, producer_job_id)?;
    std::fs::rename(&temp_path, final_path)?;
    OpenOptions::new()
        .write(true)
        .open(final_path)?
        .sync_all()?;
    let final_artifact = artifact(final_path, producer_job_id)?;
    if final_artifact.bytes != temp_artifact.bytes || final_artifact.sha256 != temp_artifact.sha256
    {
        return Err(EngineError::InstallFailed(format!(
            "proof JSON identity changed during atomic publication: {}",
            final_path.display()
        )));
    }
    Ok(final_artifact)
}

fn validate_proof_json(path: &Path) -> Result<()> {
    let value: serde_json::Value = serde_json::from_reader(File::open(path)?)?;
    if !value.is_object() {
        return Err(EngineError::InstallFailed(format!(
            "proof JSON artifact is not an object: {}",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) fn validate_proof_export_zip(path: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(path)?).map_err(|error| {
        EngineError::InstallFailed(format!("proof export ZIP is invalid: {error}"))
    })?;
    let mut names = BTreeSet::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            EngineError::InstallFailed(format!("proof export ZIP entry is invalid: {error}"))
        })?;
        let name = entry.name().replace('\\', "/");
        if name.starts_with('/') || name.split('/').any(|part| part == "..") {
            return Err(EngineError::InstallFailed(format!(
                "proof export ZIP contains an unsafe path: {name}"
            )));
        }
        if !entry.is_dir() {
            std::io::copy(&mut entry, &mut std::io::sink())?;
            names.insert(name);
        }
    }
    let required_exact = [
        "dub_preview/mix_dub_preview_v1.wav",
        "dub_preview/mux_dub_preview_v1.mkv",
        "provenance/manifest.json",
    ];
    if !required_exact.iter().all(|name| names.contains(*name))
        || !names
            .iter()
            .any(|name| name.starts_with("subtitles/source."))
        || !names
            .iter()
            .any(|name| name.starts_with("subtitles/translated."))
    {
        return Err(EngineError::InstallFailed(format!(
            "proof export ZIP is missing required dub, captions, or provenance members: {}",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) fn validate_proof_mkv(paths: &AppPaths, path: &Path) -> Result<()> {
    let ffprobe = [
        paths.tools_dir().join("ffmpeg").join("ffprobe.exe"),
        paths
            .tools_dir()
            .join("ffmpeg")
            .join("bin")
            .join("ffprobe.exe"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
    .ok_or_else(|| {
        EngineError::InstallFailed("proof MKV validator ffprobe is missing".to_string())
    })?;
    let output = crate::cmd::command(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type:format=format_name",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err(EngineError::InstallFailed(format!(
            "proof MKV ffprobe failed with status {}",
            output.status
        )));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let types = value
        .get("streams")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|stream| stream.get("codec_type").and_then(serde_json::Value::as_str))
        .collect::<BTreeSet<_>>();
    let format_name = value
        .pointer("/format/format_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if !format_name.split(',').any(|value| value == "matroska")
        || !["video", "audio", "subtitle"]
            .iter()
            .all(|required| types.contains(required))
    {
        return Err(EngineError::InstallFailed(
            "proof MKV lacks Matroska, video, dubbed audio, or subtitle semantics".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn wav_is_non_silent(path: &Path) -> Result<bool> {
    let mut reader = WavReader::open(path).map_err(|error| {
        EngineError::InstallFailed(format!("failed to read {}: {error}", path.display()))
    })?;
    match reader.spec().sample_format {
        SampleFormat::Int => {
            for sample in reader.samples::<i32>() {
                if sample.map_err(|error| {
                    EngineError::InstallFailed(format!("failed to read WAV sample: {error}"))
                })? != 0
                {
                    return Ok(true);
                }
            }
        }
        SampleFormat::Float => {
            for sample in reader.samples::<f32>() {
                if sample
                    .map_err(|error| {
                        EngineError::InstallFailed(format!("failed to read WAV sample: {error}"))
                    })?
                    .abs()
                    > 0.000_001
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn newest_mkv(dir: &Path) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in std::fs::read_dir(&current)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .and_then(|value| value.to_str())
                .map(|value| value.eq_ignore_ascii_case("mkv"))
                .unwrap_or(false)
            {
                let modified = std::fs::metadata(&path)
                    .and_then(|metadata| metadata.modified())
                    .unwrap_or(UNIX_EPOCH);
                candidates.push((modified, path));
            }
        }
    }
    candidates
        .into_iter()
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
        .ok_or_else(|| EngineError::InstallFailed("muxed MKV output is missing".to_string()))
}

pub(crate) fn preflight(paths: &AppPaths) -> Result<String> {
    let ffmpeg = tools::ffmpeg_tools_status(paths);
    if !ffmpeg.installed || ffmpeg.ffmpeg_version.is_none() || ffmpeg.ffprobe_version.is_none() {
        return Err(EngineError::InstallFailed(
            "offline proof preflight failed: bundled ffmpeg/ffprobe is not ready".to_string(),
        ));
    }
    let python = tools::python_toolchain_status(paths);
    if !python.base_available
        || !python.venv_exists
        || python.venv_python_version.is_none()
        || python.venv_pip_version.is_none()
    {
        return Err(EngineError::InstallFailed(
            "offline proof preflight failed: bundled Python environment is not ready".to_string(),
        ));
    }
    if !tools::demucs_pack_status(paths).installed {
        return Err(EngineError::InstallFailed(
            "offline proof preflight failed: bundled separation pack is not ready".to_string(),
        ));
    }
    let diarization = tools::diarization_pack_status(paths);
    if !diarization.installed {
        return Err(EngineError::InstallFailed(format!(
            "offline proof preflight failed: bundled diarization pack is not ready ({})",
            diarization.status_detail
        )));
    }
    let neural = tools::tts_neural_local_v1_pack_status(paths);
    if !neural.installed {
        return Err(EngineError::InstallFailed(format!(
            "offline proof preflight failed: bundled neural TTS pack is not ready ({})",
            neural.status_detail
        )));
    }
    let voice = tools::tts_voice_preserving_local_v1_pack_status(paths);
    if !voice.installed {
        return Err(EngineError::InstallFailed(format!(
            "offline proof preflight failed: bundled voice-preserving pack is not ready ({})",
            voice.status_detail
        )));
    }
    let cosyvoice = tools::cosyvoice_pack_status(paths);
    if !cosyvoice.installed {
        return Err(EngineError::InstallFailed(format!(
            "offline proof preflight failed: bundled CosyVoice pack is not ready ({})",
            cosyvoice.status_detail
        )));
    }
    let model_id = paths.effective_asr_model_id();
    ModelStore::new(paths.clone()).verify_model_by_id(&model_id)?;
    Ok(model_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_rejects_empty_file_and_hashes_nonempty_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let empty = dir.path().join("empty.bin");
        std::fs::write(&empty, []).expect("write empty");
        assert!(artifact(&empty, "job-empty").is_err());
        let full = dir.path().join("full.bin");
        std::fs::write(&full, b"voxvulgi").expect("write full");
        let observed = artifact(&full, "job-full").expect("artifact");
        assert_eq!(observed.bytes, 8);
        assert_eq!(observed.sha256.len(), 64);
    }

    #[test]
    fn newest_mkv_never_accepts_mp4() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("preview.mp4"), b"mp4").expect("write mp4");
        assert!(newest_mkv(dir.path()).is_err());
        let nested = dir.path().join("nested");
        std::fs::create_dir_all(&nested).expect("nested");
        let mkv = nested.join("preview.mkv");
        std::fs::write(&mkv, b"mkv").expect("write mkv");
        assert_eq!(newest_mkv(dir.path()).expect("mkv"), mkv);
    }

    #[test]
    fn atomic_artifact_validation_failure_never_publishes_final_or_success_receipts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.bin");
        let final_path = dir.path().join("localized_dub.mkv");
        std::fs::write(&source, b"corrupt-nonempty-mux").expect("source");
        let run_id = "a".repeat(32);
        let result =
            publish_proof_artifact_atomic(&source, &final_path, &run_id, "mux-job", |_| {
                Err(EngineError::InstallFailed(
                    "deterministic semantic rejection".to_string(),
                ))
            });
        assert!(result.is_err());
        assert!(!final_path.exists());
        assert!(!dir.path().join("proof_summary.json").exists());
        assert!(!dir.path().join("terminal_status.json").exists());
        assert!(dir
            .path()
            .join(format!(".{run_id}.localized_dub.mkv.tmp"))
            .is_file());
    }

    #[test]
    fn atomic_json_publication_is_create_new_and_producer_bound() {
        let dir = tempfile::tempdir().expect("tempdir");
        let final_path = dir.path().join("proof_summary.json");
        let run_id = "b".repeat(32);
        let artifact = publish_proof_json_atomic(
            &serde_json::json!({"schema_version": 2, "outcome": "succeeded"}),
            &final_path,
            &run_id,
            &run_id,
        )
        .expect("publish JSON");
        assert_eq!(artifact.producer_job_id, run_id);
        let before = std::fs::read(&final_path).expect("summary bytes");
        assert!(publish_proof_json_atomic(
            &serde_json::json!({"schema_version": 2, "outcome": "forged"}),
            &final_path,
            &run_id,
            &run_id,
        )
        .is_err());
        assert_eq!(std::fs::read(&final_path).expect("summary after"), before);
    }
}
