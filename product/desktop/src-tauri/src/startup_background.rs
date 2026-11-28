//! Runtime background work started after database readiness (WP-0354 R4).
//!
//! The SQLite desktop started three things from its setup once the database was ready and only
//! when background work was allowed (not in Safe Mode, not headless): the detached yt-dlp update
//! check, offline-bundle hydration, and after it the full-byte verification of the installed
//! YouTube download helper with its progress published into the startup status. The SurrealDB
//! startup set the hydration phase to "ready" without doing any of it. This module restores
//! them; the functions below are the SQLite desktop's own, moved from `lib.rs` at 5a1d555. The
//! helper verification authenticates against the SurrealDB provider lineage instead of the
//! SQLite one.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tauri::Emitter;
use voxvulgi_engine::{download_engines, paths::AppPaths, provider_start_gate, surreal_trial::SurrealTrial, tools};

use super::{
    append_diagnostics_trace_row_best_effort, hydration_phase_label, now_epoch_ms_i64, redact_diagnostics_value,
    set_startup_phase, startup_status_from_tracker, StartupTracker, AGENT_APP_HANDLE, STARTUP_STATUS_EVENT,
};

#[derive(Debug, Clone, serde::Deserialize)]
struct OfflineBundleManifest {
    schema_version: u32,
    bundle_id: String,
    #[serde(default)]
    payload_zip: Option<String>,
    #[serde(default)]
    payload_bytes: Option<u64>,
    #[serde(default)]
    payload_sha256: Option<String>,
    #[serde(default)]
    payload_sha256_algorithm: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct CopySummary {
    copied_files: u64,
    skipped_files: u64,
    copied_bytes: u64,
}

#[derive(Debug, Default, Clone)]
struct ZipExtractSummary {
    extracted_files: u64,
    skipped_files: u64,
    extracted_bytes: u64,
}

pub(super) fn runtime_background_work_enabled(safe_mode_enabled: bool, agent_headless: bool) -> bool {
    !safe_mode_enabled && !agent_headless
}

impl StartupTracker {
    fn set_hydration_progress(
        &mut self,
        phase_id: &str,
        state: &str,
        files_planned: Option<u64>,
        files_completed: Option<u64>,
        bytes_planned: Option<u64>,
        bytes_completed: Option<u64>,
        error: Option<String>,
    ) {
        if self.hydration.terminal_outcome.is_some() {
            return;
        }
        let now = now_epoch_ms_i64();
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now;
        self.hydration.revision = self.revision;
        self.hydration.phase_id = phase_id.to_string();
        self.hydration.phase_label = hydration_phase_label(phase_id).to_string();
        self.hydration.state = state.to_string();
        self.hydration.files_planned = files_planned;
        self.hydration.files_completed = files_completed;
        self.hydration.bytes_planned = bytes_planned;
        self.hydration.bytes_completed = bytes_completed;
        self.hydration.updated_at_ms = now;
        self.hydration.error = error;
        self.hydration.admission_state = if matches!(phase_id, "ready" | "error" | "skipped") {
            "terminal"
        } else if state == "running" {
            "checkpointed_active"
        } else {
            state
        }
        .to_string();
        self.hydration.held_reason = None;
        if matches!(phase_id, "ready" | "error" | "skipped") {
            self.hydration.terminal_outcome = Some(phase_id.to_string());
        } else {
            self.hydration.terminal_outcome = None;
        }
    }

    fn apply_provider_progress(&mut self, progress: &tools::ProviderVerificationProgress) {
        if self.hydration.terminal_outcome.is_some() {
            return;
        }
        let now = now_epoch_ms_i64();
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now;
        self.hydration.revision = self.revision;
        self.hydration.phase_id = progress.phase.clone();
        self.hydration.phase_label = hydration_phase_label(&progress.phase).to_string();
        self.hydration.state = progress.state.clone();
        self.hydration.files_completed = Some(progress.files_completed);
        self.hydration.files_planned = progress.files_planned;
        self.hydration.bytes_completed = Some(progress.bytes_completed);
        self.hydration.bytes_planned = progress.bytes_planned;
        self.hydration.provider_scan_count = Some(progress.scan_count);
        self.hydration.updated_at_ms = now;
        self.hydration.error = progress.error.clone();
        self.hydration.provider_revision = Some(progress.revision);
        self.hydration.provider_source_identity = Some(progress.source_identity.clone());
        self.hydration.provider_updated_at_ms = Some(progress.updated_at_ms);
        self.hydration.provider_progress_fresh = now
            .saturating_sub(progress.updated_at_ms)
            .clamp(0, i64::MAX)
            <= 5_000;
        self.hydration.admission_state = if progress.foreground_pressure_active {
            "foreground_yielding"
        } else if progress.state == "running" {
            "checkpointed_active"
        } else {
            progress.state.as_str()
        }
        .to_string();
        self.hydration.held_reason = progress.held_reason.clone();
        self.hydration.resource_policy = progress.resource_policy.clone();
    }
}

#[allow(clippy::too_many_arguments)]
fn set_startup_hydration_progress(
    startup: &Arc<Mutex<StartupTracker>>,
    paths: &AppPaths,
    phase_id: &str,
    state: &str,
    files_planned: Option<u64>,
    files_completed: Option<u64>,
    bytes_planned: Option<u64>,
    bytes_completed: Option<u64>,
    error: Option<String>,
) {
    let snapshot = if let Ok(mut tracker) = startup.lock() {
        tracker.set_hydration_progress(
            phase_id,
            state,
            files_planned,
            files_completed,
            bytes_planned,
            bytes_completed,
            error.clone(),
        );
        Some(startup_status_from_tracker(&tracker))
    } else {
        None
    };
    append_diagnostics_trace_row_best_effort(
        paths,
        "startup_hydration_progress",
        serde_json::json!({
            "phase_id": phase_id,
            "label": hydration_phase_label(phase_id),
            "state": state,
            "files_planned": files_planned,
            "files_completed": files_completed,
            "bytes_planned": bytes_planned,
            "bytes_completed": bytes_completed,
            "error": error,
            "revision": snapshot.as_ref().map(|status| status.revision),
        }),
        if state == "error" { "error" } else { "info" },
    );
    if let (Some(app), Some(snapshot)) = (AGENT_APP_HANDLE.get(), snapshot) {
        let _ = app.emit(STARTUP_STATUS_EVENT, snapshot);
    }
}

fn publish_provider_verification_progress(
    startup: &Arc<Mutex<StartupTracker>>,
    paths: &AppPaths,
    progress: &tools::ProviderVerificationProgress,
) {
    let snapshot = if let Ok(mut tracker) = startup.lock() {
        tracker.apply_provider_progress(progress);
        Some(startup_status_from_tracker(&tracker))
    } else {
        None
    };
    append_diagnostics_trace_row_best_effort(
        paths,
        "startup_hydration_progress",
        serde_json::json!({
            "phase_id": progress.phase,
            "label": hydration_phase_label(&progress.phase),
            "state": progress.state,
            "files_completed": progress.files_completed,
            "bytes_completed": progress.bytes_completed,
            "provider_revision": progress.revision,
            "provider_source_identity": progress.source_identity,
            "provider_updated_at_ms": progress.updated_at_ms,
            "provider_progress_fresh": now_epoch_ms_i64().saturating_sub(progress.updated_at_ms) <= 5_000,
            "admission_state": if progress.foreground_pressure_active { "foreground_yielding" } else { "checkpointed_active" },
            "foreground_pressure_active": progress.foreground_pressure_active,
            "held_reason": progress.held_reason,
            "resource_policy": progress.resource_policy,
            "error": progress.error,
            "revision": snapshot.as_ref().map(|status| status.revision),
        }),
        if progress.state == "error" {
            "error"
        } else {
            "info"
        },
    );
    if let (Some(app), Some(snapshot)) = (AGENT_APP_HANDLE.get(), snapshot) {
        let _ = app.emit(STARTUP_STATUS_EVENT, snapshot);
    }
}

fn spawn_download_engine_startup_update(paths: AppPaths) {
    let check = provider_start_gate::ToolUpdateCheck::begin(&paths);
    std::thread::spawn(move || {
        let _check = check;
        let started = Instant::now();
        let result = download_engines::check_and_update_packaged_ytdlp(&paths, false);
        let update_ok = result.error.is_none();
        append_diagnostics_trace_row_best_effort(
            &paths,
            "download_engine_startup_update",
            serde_json::json!({
                "outcome": if update_ok { "checked" } else { "unavailable" },
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "status": result.status,
                "latest_version": result.latest_version,
                "updated": result.updated,
                "error": result.error,
            }),
            if update_ok { "info" } else { "warn" },
        );
    });
}

fn is_safe_relative_path(path: &std::path::Path) -> bool {
    !path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    })
}

fn extract_payload_zip_best_effort(
    zip_path: &std::path::Path,
    paths: &AppPaths,
) -> Result<ZipExtractSummary, String> {
    use zip::result::ZipError;

    let file = std::fs::File::open(zip_path).map_err(|e| {
        format!(
            "failed to open payload zip {}: {e}",
            zip_path.to_string_lossy()
        )
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        format!(
            "failed to read payload zip {}: {e}",
            zip_path.to_string_lossy()
        )
    })?;

    let mut summary = ZipExtractSummary::default();

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| match e {
            ZipError::FileNotFound => "payload zip entry missing".to_string(),
            other => format!("payload zip read failed: {other}"),
        })?;

        let name = entry.name().replace('\\', "/");

        let (dst_root, rel) = if let Some(rest) = name.strip_prefix("tools/") {
            (paths.tools_dir(), rest)
        } else if let Some(rest) = name.strip_prefix("models/") {
            (paths.models_dir(), rest)
        } else if let Some(rest) = name.strip_prefix("cache/huggingface/") {
            (paths.huggingface_cache_dir(), rest)
        } else {
            continue;
        };

        let rel = rel.trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }

        let rel_path = std::path::Path::new(rel);
        if !is_safe_relative_path(rel_path) {
            return Err(format!("unsafe payload zip path: {name}"));
        }

        let out_path = dst_root.join(rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)
                .map_err(|e| format!("failed to create dir {}: {e}", out_path.to_string_lossy()))?;
            continue;
        }

        if let Ok(meta) = std::fs::metadata(&out_path) {
            let expected = entry.size();
            if expected > 0 && meta.is_file() && meta.len() == expected {
                summary.skipped_files += 1;
                continue;
            }
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.to_string_lossy()))?;
        }

        let tmp = out_path.with_extension("extracting");
        let _ = std::fs::remove_file(&tmp);

        {
            let mut out_file = std::fs::File::create(&tmp)
                .map_err(|e| format!("failed to create file {}: {e}", tmp.to_string_lossy()))?;
            std::io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("failed to extract {}: {e}", name))?;
        }

        if out_path.exists() {
            let _ = std::fs::remove_file(&out_path);
        }
        if std::fs::rename(&tmp, &out_path).is_err() {
            std::fs::copy(&tmp, &out_path).map_err(|e| {
                format!(
                    "failed to finalize extract {} -> {}: {e}",
                    tmp.to_string_lossy(),
                    out_path.to_string_lossy()
                )
            })?;
            let _ = std::fs::remove_file(&tmp);
        }

        summary.extracted_files += 1;
        summary.extracted_bytes += entry.size();
    }

    Ok(summary)
}

fn find_offline_bundle_root(resource_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let candidates = [
        resource_dir.join("offline"),
        resource_dir.join("resources").join("offline"),
        resource_dir.join("offline_bundle"),
        resource_dir.join("resources").join("offline_bundle"),
    ];

    for candidate in candidates {
        let manifest_path = candidate.join("manifest.json");
        if manifest_path.is_file() {
            return Some(candidate);
        }
    }

    None
}

fn read_offline_bundle_manifest(
    bundle_root: &std::path::Path,
) -> Result<OfflineBundleManifest, String> {
    let manifest_path = bundle_root.join("manifest.json");
    let bytes = std::fs::read(&manifest_path).map_err(|e| {
        format!(
            "failed to read offline bundle manifest {}: {e}",
            manifest_path.to_string_lossy()
        )
    })?;
    serde_json::from_slice::<OfflineBundleManifest>(&bytes).map_err(|e| {
        format!(
            "offline bundle manifest is invalid JSON ({}): {e}",
            manifest_path.to_string_lossy()
        )
    })
}

fn sha256_hex_file(path: &std::path::Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        format!(
            "failed to open file {} for hashing: {e}",
            path.to_string_lossy()
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 1024 * 1024];
    loop {
        use std::io::Read as _;
        let read = file.read(&mut buf).map_err(|e| {
            format!(
                "failed to read file {} for hashing: {e}",
                path.to_string_lossy()
            )
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode_upper(hasher.finalize()))
}

fn verify_offline_payload_integrity(
    manifest: &OfflineBundleManifest,
    payload_zip_path: &std::path::Path,
) -> Result<(), String> {
    if let Some(expected_bytes) = manifest.payload_bytes {
        let actual_bytes = std::fs::metadata(payload_zip_path)
            .map_err(|e| {
                format!(
                    "failed to stat payload zip {}: {e}",
                    payload_zip_path.to_string_lossy()
                )
            })?
            .len();
        if actual_bytes != expected_bytes {
            return Err(format!(
                "offline bundle payload byte mismatch for {}: expected={} actual={}",
                payload_zip_path.to_string_lossy(),
                expected_bytes,
                actual_bytes
            ));
        }
    }

    if let Some(expected_sha256) = manifest
        .payload_sha256
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        let algorithm = manifest
            .payload_sha256_algorithm
            .as_deref()
            .unwrap_or("sha256")
            .trim()
            .to_ascii_lowercase();
        if algorithm != "sha256" {
            return Err(format!(
                "unsupported offline payload hash algorithm: {}",
                manifest
                    .payload_sha256_algorithm
                    .as_deref()
                    .unwrap_or("sha256")
            ));
        }
        let actual = sha256_hex_file(payload_zip_path)?;
        if !actual.eq_ignore_ascii_case(expected_sha256) {
            return Err(format!(
                "offline bundle payload sha256 mismatch for {}: expected={} actual={}",
                payload_zip_path.to_string_lossy(),
                expected_sha256,
                actual
            ));
        }
    }

    Ok(())
}

fn offline_bundle_marker_path(paths: &AppPaths) -> std::path::PathBuf {
    paths.config_dir().join("offline_bundle_applied_v1.json")
}

fn offline_bundle_already_applied(paths: &AppPaths, bundle_id: &str) -> bool {
    let marker = offline_bundle_marker_path(paths);
    let Ok(bytes) = std::fs::read(marker) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    v.get("bundle_id")
        .and_then(|s| s.as_str())
        .map(|s| s == bundle_id)
        .unwrap_or(false)
}

fn write_offline_bundle_marker(
    paths: &AppPaths,
    bundle_root: &std::path::Path,
    bundle_id: &str,
) -> Result<(), String> {
    let marker = offline_bundle_marker_path(paths);
    if let Some(parent) = marker.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let record = serde_json::json!({
        "schema_version": 1,
        "bundle_id": bundle_id,
        "bundle_root": bundle_root.to_string_lossy(),
        "applied_at_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
    });

    std::fs::write(
        &marker,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&record).unwrap_or_else(|_| "{}".to_string())
        ),
    )
    .map_err(|e| {
        format!(
            "failed to write offline bundle marker {}: {e}",
            marker.to_string_lossy()
        )
    })?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OfflineBundleRuntimeReadyFlags {
    ffmpeg_installed: bool,
    ytdlp_available: bool,
    js_runtime_available: bool,
    node_installed: bool,
    youtube_po_provider_installed: bool,
    portable_python_installed: bool,
    venv_ready: bool,
    diarization_installed: bool,
    neural_tts_installed: bool,
    voice_preserving_installed: bool,
}

fn offline_bundle_runtime_ready_from_flags(flags: OfflineBundleRuntimeReadyFlags) -> bool {
    flags.ffmpeg_installed
        && flags.ytdlp_available
        && flags.js_runtime_available
        && flags.node_installed
        && flags.youtube_po_provider_installed
        && flags.portable_python_installed
        && flags.venv_ready
        && flags.diarization_installed
        && flags.neural_tts_installed
        && flags.voice_preserving_installed
}

fn offline_bundle_runtime_already_ready(paths: &AppPaths) -> bool {
    let ffmpeg = tools::ffmpeg_tools_status(paths);
    let ytdlp = tools::ytdlp_tools_status(paths);
    let js_runtime = tools::js_runtime_tools_status(paths);
    let python = tools::python_toolchain_status(paths);
    let portable_python = tools::portable_python_status(paths);
    let diarization = tools::diarization_pack_status(paths);
    let neural_tts = tools::tts_neural_local_v1_pack_status(paths);
    let voice_preserving = tools::tts_voice_preserving_local_v1_pack_status(paths);

    offline_bundle_runtime_ready_from_flags(OfflineBundleRuntimeReadyFlags {
        ffmpeg_installed: ffmpeg.installed,
        ytdlp_available: ytdlp.available,
        js_runtime_available: js_runtime.available,
        node_installed: paths.node_exe().exists() && paths.node_npm_cmd().exists(),
        youtube_po_provider_installed: paths.youtube_po_provider_entrypoint().exists(),
        portable_python_installed: portable_python.installed,
        venv_ready: python.venv_exists && python.venv_python_version.is_some(),
        diarization_installed: diarization.installed,
        neural_tts_installed: neural_tts.installed,
        voice_preserving_installed: voice_preserving.installed,
    })
}

fn copy_tree_best_effort(
    src_root: &std::path::Path,
    dst_root: &std::path::Path,
) -> Result<CopySummary, String> {
    if !src_root.exists() {
        return Ok(CopySummary::default());
    }

    let mut summary = CopySummary::default();
    let mut stack: Vec<std::path::PathBuf> = vec![src_root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| format!("failed to read dir {}: {e}", dir.to_string_lossy()))?;

        for entry in entries.flatten() {
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(v) => v,
                Err(_) => continue,
            };

            let rel = match path.strip_prefix(src_root) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let dst = dst_root.join(rel);

            if file_type.is_dir() {
                std::fs::create_dir_all(&dst)
                    .map_err(|e| format!("failed to create dir {}: {e}", dst.to_string_lossy()))?;
                stack.push(path);
                continue;
            }

            if !file_type.is_file() {
                continue;
            }

            let src_meta = match std::fs::metadata(&path) {
                Ok(v) => v,
                Err(_) => continue,
            };

            if let Ok(dst_meta) = std::fs::metadata(&dst) {
                if dst_meta.len() == src_meta.len() && src_meta.len() > 0 {
                    summary.skipped_files += 1;
                    continue;
                }
            }

            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!("failed to create dir {}: {e}", parent.to_string_lossy())
                })?;
            }

            let tmp = dst.with_extension("copying");
            let _ = std::fs::remove_file(&tmp);

            std::fs::copy(&path, &tmp).map_err(|e| {
                format!(
                    "failed to copy {} -> {}: {e}",
                    path.to_string_lossy(),
                    tmp.to_string_lossy()
                )
            })?;

            if dst.exists() {
                let _ = std::fs::remove_file(&dst);
            }
            if std::fs::rename(&tmp, &dst).is_err() {
                std::fs::copy(&tmp, &dst).map_err(|e| {
                    format!(
                        "failed to finalize copy {} -> {}: {e}",
                        tmp.to_string_lossy(),
                        dst.to_string_lossy()
                    )
                })?;
                let _ = std::fs::remove_file(&tmp);
            }

            summary.copied_files += 1;
            summary.copied_bytes += src_meta.len();
        }
    }

    Ok(summary)
}

fn patch_venv_pyvenv_cfg_best_effort(paths: &AppPaths) -> Result<(), String> {
    let venv_dir = paths.python_venv_dir();
    let cfg_path = venv_dir.join("pyvenv.cfg");
    if !cfg_path.is_file() {
        return Ok(());
    }

    let portable_dir = paths.python_portable_dir();
    let portable_python = paths.python_portable_python_exe();
    if !portable_python.is_file() {
        return Ok(());
    }

    let raw = std::fs::read_to_string(&cfg_path)
        .map_err(|e| format!("failed to read {}: {e}", cfg_path.to_string_lossy()))?;

    let mut out: Vec<String> = Vec::new();
    let mut wrote_home = false;
    let mut wrote_executable = false;
    let mut wrote_command = false;

    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("home =") {
            out.push(format!("home = {}", portable_dir.to_string_lossy()));
            wrote_home = true;
            continue;
        }
        if trimmed.starts_with("executable =") {
            out.push(format!(
                "executable = {}",
                portable_python.to_string_lossy()
            ));
            wrote_executable = true;
            continue;
        }
        if trimmed.starts_with("command =") {
            out.push(format!(
                "command = {} -m venv {}",
                portable_python.to_string_lossy(),
                venv_dir.to_string_lossy()
            ));
            wrote_command = true;
            continue;
        }
        out.push(line.to_string());
    }

    if !wrote_home {
        out.push(format!("home = {}", portable_dir.to_string_lossy()));
    }
    if !wrote_executable {
        out.push(format!(
            "executable = {}",
            portable_python.to_string_lossy()
        ));
    }
    if !wrote_command {
        out.push(format!(
            "command = {} -m venv {}",
            portable_python.to_string_lossy(),
            venv_dir.to_string_lossy()
        ));
    }

    std::fs::write(&cfg_path, format!("{}\n", out.join("\n")))
        .map_err(|e| format!("failed to write {}: {e}", cfg_path.to_string_lossy()))?;
    Ok(())
}

fn apply_offline_bundle_if_present(
    paths: &AppPaths,
    resource_dir: &std::path::Path,
) -> Result<(), String> {
    if paths.managed_offline() {
        return Ok(());
    }
    let Some(bundle_root) = find_offline_bundle_root(resource_dir) else {
        return Ok(());
    };

    let manifest = read_offline_bundle_manifest(&bundle_root)?;
    if manifest.schema_version != 1 {
        return Err(format!(
            "unsupported offline bundle schema_version: {}",
            manifest.schema_version
        ));
    }

    patch_venv_pyvenv_cfg_best_effort(paths)?;

    if offline_bundle_already_applied(paths, &manifest.bundle_id) {
        return Ok(());
    }

    if offline_bundle_runtime_already_ready(paths) {
        write_offline_bundle_marker(paths, &bundle_root, &manifest.bundle_id)?;
        eprintln!(
            "offline bundle: runtime already ready; recorded bundle_id={} without rehydrating payload",
            manifest.bundle_id,
        );
        return Ok(());
    }

    eprintln!(
        "offline bundle: applying bundle_id={} from {} into {}",
        manifest.bundle_id,
        bundle_root.to_string_lossy(),
        paths.base_dir.to_string_lossy()
    );

    let payload_zip_name = manifest
        .payload_zip
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "payload.zip".to_string());
    let payload_zip_path = bundle_root.join(&payload_zip_name);

    if payload_zip_path.is_file() {
        verify_offline_payload_integrity(&manifest, &payload_zip_path)?;
        let sum = extract_payload_zip_best_effort(&payload_zip_path, paths)?;
        patch_venv_pyvenv_cfg_best_effort(paths)?;
        write_offline_bundle_marker(paths, &bundle_root, &manifest.bundle_id)?;

        eprintln!(
            "offline bundle: extracted payload zip {} (files={} bytes={} skipped={})",
            payload_zip_name, sum.extracted_files, sum.extracted_bytes, sum.skipped_files,
        );

        return Ok(());
    }

    // Back-compat: directory-based bundle format.
    let tools_src = bundle_root.join("tools");
    let models_src = bundle_root.join("models");
    let hf_cache_src = bundle_root.join("cache").join("huggingface");

    if !tools_src.exists() && !models_src.exists() && !hf_cache_src.exists() {
        return Err(format!(
            "offline bundle is missing payload.zip and has no legacy directories (bundle_root={})",
            bundle_root.to_string_lossy()
        ));
    }

    let tools_sum = copy_tree_best_effort(&tools_src, &paths.tools_dir())?;
    let models_sum = copy_tree_best_effort(&models_src, &paths.models_dir())?;
    let hf_sum = copy_tree_best_effort(&hf_cache_src, &paths.huggingface_cache_dir())?;

    patch_venv_pyvenv_cfg_best_effort(paths)?;
    write_offline_bundle_marker(paths, &bundle_root, &manifest.bundle_id)?;

    eprintln!(
        "offline bundle: copied tools(files={} bytes={} skipped={}), models(files={} bytes={} skipped={}), hf_cache(files={} bytes={} skipped={})",
        tools_sum.copied_files,
        tools_sum.copied_bytes,
        tools_sum.skipped_files,
        models_sum.copied_files,
        models_sum.copied_bytes,
        models_sum.skipped_files,
        hf_sum.copied_files,
        hf_sum.copied_bytes,
        hf_sum.skipped_files,
    );

    Ok(())
}

fn offline_provider_verification_startup_outcome(
    verification: Result<(), String>,
) -> (&'static str, Option<String>) {
    match verification {
        Ok(()) => ("ready", None),
        Err(error) => {
            let redacted = redact_diagnostics_value(serde_json::Value::String(error))
                .as_str()
                .unwrap_or("provider integrity verification failed")
                .to_string();
            ("error", Some(redacted))
        }
    }
}

/// One hydration progress step and, when given, the matching `offline_bundle` phase state.
fn hydration_step(
    startup: &Arc<Mutex<StartupTracker>>, paths: &AppPaths, phase_id: &str, state: &str,
    offline_bundle: Option<&str>, error: Option<String>,
) {
    set_startup_hydration_progress(startup, paths, phase_id, state, None, None, None, None, error.clone());
    if let Some(phase) = offline_bundle {
        set_startup_phase(startup, paths, "offline_bundle", phase, error);
    }
}

/// Starts the runtime background work of the SQLite desktop's setup. The caller has already
/// brought the database to ready (VV-STARTUP-001); nothing here runs before that. In Safe Mode or
/// a headless launch nothing is started and the phase records why, as before.
pub(super) fn start(
    store: Arc<SurrealTrial>, paths: &AppPaths, startup: &Arc<Mutex<StartupTracker>>,
    resource_dir: Option<std::path::PathBuf>, safe_mode_enabled: bool, agent_headless: bool,
) {
    let runtime_background_work = runtime_background_work_enabled(safe_mode_enabled, agent_headless);
    if !runtime_background_work {
        // Headless inspection suppresses hydration independently of Safe Mode.
        let skip_state = if agent_headless { "skipped_headless" } else { "skipped" };
        hydration_step(startup, paths, "skipped", "skipped", Some(skip_state), None);
        return;
    }
    // This is deliberately detached and failure-tolerant: database readiness remains the startup
    // predecessor, while an offline network or rejected candidate must never hold the UI or
    // change startup success.
    spawn_download_engine_startup_update(paths.clone());
    // Ends when the hydration thread returns, on every path; YouTube work waits for it.
    let verification = provider_start_gate::HelperVerification::begin(paths);
    let Some(resource_dir) = resource_dir else {
        hydration_step(startup, paths, "error", "error", Some("error"), Some("resource directory unavailable".to_string()));
        return;
    };
    hydration_step(startup, paths, "bundle_discovery", "pending", Some("pending"), None);
    let startup_for_thread = Arc::clone(startup);
    let paths_for_bundle = paths.clone();
    std::thread::spawn(move || {
        let verification_gate = verification;
        let warm_store = Arc::clone(&store);
        let (startup, paths) = (&startup_for_thread, &paths_for_bundle);
        hydration_step(startup, paths, "bundle_discovery", "running", Some("running"), None);
        hydration_step(startup, paths, "bundle_application", "running", None, None);
        if let Err(error) = apply_offline_bundle_if_present(paths, &resource_dir) {
            hydration_step(startup, paths, "error", "error", Some("error"), Some(error));
            return;
        }
        hydration_step(startup, paths, "provider_manifest_load", "running", None, None);
        // Full production dependency-tree authentication is intentionally performed only on this
        // background hydration boundary. Hot Options status polling reads the current-process
        // attestation and never treats a persisted receipt as executable trust.
        hydration_step(startup, paths, "provider_tree_verify", "running", None, None);
        let verification_paths = paths.clone();
        let verification_thread = std::thread::Builder::new()
            .name("provider-integrity-single-flight".to_string())
            .spawn(move || tools::verify_trial_youtube_po_provider_installation(&verification_paths, &store));
        let verification_thread = match verification_thread {
            Ok(thread) => thread,
            Err(error) => {
                let error = format!("provider integrity verification thread failed to start: {error}");
                hydration_step(startup, paths, "error", "error", Some("error"), Some(error));
                return;
            }
        };
        let mut last_provider_revision = None;
        while !verification_thread.is_finished() {
            if let Some(progress) = tools::youtube_po_provider_verification_progress(paths) {
                if last_provider_revision != Some(progress.revision) {
                    last_provider_revision = Some(progress.revision);
                    publish_provider_verification_progress(startup, paths, &progress);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let provider_integrity = match verification_thread.join() {
            Ok(result) => result,
            Err(_) => {
                let error = "provider integrity verification thread panicked".to_string();
                hydration_step(startup, paths, "error", "error", Some("error"), Some(error));
                return;
            }
        };
        if let Some(progress) = tools::youtube_po_provider_verification_progress(paths) {
            if last_provider_revision != Some(progress.revision) {
                publish_provider_verification_progress(startup, paths, &progress);
            }
        }
        let provider_integrity_ready = matches!(&provider_integrity, Ok(status) if status.installed);
        append_diagnostics_trace_row_best_effort(
            paths,
            "youtube_provider_integrity_verified",
            match &provider_integrity {
                Ok(status) => serde_json::json!({
                    "installed": status.installed,
                    "tree_sha256_hex": status.node_modules_tree_sha256_hex,
                    "verified_at_ms": status.node_modules_verified_at_ms,
                }),
                Err(error) => serde_json::json!({"installed": false, "error": error.to_string()}),
            },
            if provider_integrity_ready { "info" } else { "warn" },
        );
        let verification = match &provider_integrity {
            Ok(status) if status.installed => Ok(()),
            Ok(status) => Err(status.readiness_error.clone().unwrap_or_else(|| {
                "provider integrity verification did not establish executable readiness".to_string()
            })),
            Err(error) => Err(error.to_string()),
        };
        hydration_step(
            startup, paths, "provider_attestation_publish",
            if verification.is_ok() { "ready" } else { "error" }, None, verification.as_ref().err().cloned(),
        );
        let verified = verification.is_ok();
        let (phase, error) = offline_provider_verification_startup_outcome(verification);
        hydration_step(startup, paths, phase, phase, Some(phase), error);
        // YouTube work may start now; the helper start below does not hold it.
        drop(verification_gate);
        if verified && youtube_sign_in_saved(paths) {
            let _ = tools::warm_trial_youtube_po_provider(paths, &warm_store);
        }
    });
}

/// A YouTube sign-in is saved and YouTube has not rejected it, so the helper will be needed.
fn youtube_sign_in_saved(paths: &AppPaths) -> bool {
    voxvulgi_engine::config::load_youtube_auth_config(paths).is_ok_and(|auth| {
        auth.netscape_cookie_json.as_deref().is_some_and(|cookie| !cookie.trim().is_empty())
            && auth.reconnect_required_at_ms.is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_bundle_runtime_ready_requires_localization_voice_runtime() {
        let ready = OfflineBundleRuntimeReadyFlags {
            ffmpeg_installed: true,
            ytdlp_available: true,
            js_runtime_available: true,
            node_installed: true,
            youtube_po_provider_installed: true,
            portable_python_installed: true,
            venv_ready: true,
            diarization_installed: true,
            neural_tts_installed: true,
            voice_preserving_installed: true,
        };
        assert!(offline_bundle_runtime_ready_from_flags(ready));
        let mut missing = ready;
        missing.voice_preserving_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing));
        let mut missing = ready;
        missing.diarization_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing));
        let mut missing = ready;
        missing.venv_ready = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing));
        let mut missing = ready;
        missing.node_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing));
        let mut missing = ready;
        missing.youtube_po_provider_installed = false;
        assert!(!offline_bundle_runtime_ready_from_flags(missing));
    }

    #[test]
    fn offline_startup_ready_requires_verified_provider_and_redacts_failure() {
        assert_eq!(offline_provider_verification_startup_outcome(Ok(())), ("ready", None));
        let (phase, error) = offline_provider_verification_startup_outcome(Err(
            "provider verification failed Authorization: Bearer fake-secret token=also-secret".to_string(),
        ));
        let error = error.expect("redacted startup error");
        assert_eq!(phase, "error");
        assert!(!error.contains("fake-secret"));
        assert!(!error.contains("also-secret"));
        assert!(error.contains("provider verification failed"));
    }

    /// WP-0354 R4: Safe Mode and headless launches start none of the background work and record
    /// why; without a bundle in the resources nothing is applied and nothing is written.
    #[test]
    fn wp0354_quiet_modes_skip_background_work_and_record_the_reason() {
        assert!(runtime_background_work_enabled(false, false));
        assert!(!runtime_background_work_enabled(true, false));
        assert!(!runtime_background_work_enabled(false, true));
        let source = include_str!("startup_background.rs");
        let start = &source[source.find("\npub(super) fn start(").unwrap()..];
        let skip = &start[..start.find("spawn_download_engine_startup_update(paths.clone());").unwrap()];
        assert!(skip.contains("if !runtime_background_work {") && skip.contains("return;"));
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        for (headless, expected) in [(true, "skipped_headless"), (false, "skipped_safe_mode")] {
            let tracker = Arc::new(Mutex::new(StartupTracker::new()));
            let skip_state = if headless { "skipped_headless" } else { "skipped" };
            hydration_step(&tracker, &paths, "skipped", "skipped", Some(skip_state), None);
            let tracker = tracker.lock().unwrap();
            assert_eq!(tracker.offline_bundle_state, expected);
            assert_eq!(tracker.hydration.terminal_outcome.as_deref(), Some("skipped"));
        }
        assert!(apply_offline_bundle_if_present(&paths, dir.path()).is_ok());
        assert!(!offline_bundle_marker_path(&paths).exists());
    }

    #[test]
    fn wp0354_provider_progress_reaches_the_startup_status() {
        let mut tracker = StartupTracker::new();
        let before = tracker.revision;
        tracker.apply_provider_progress(&tools::ProviderVerificationProgress {
            schema_version: 1, semantic_key: "key".into(), source_identity: "source".into(),
            phase: "provider_tree_verify".into(), state: "running".into(), revision: 7,
            files_completed: 12, files_planned: Some(40), bytes_completed: 3_000, bytes_planned: Some(9_000),
            scan_count: 1, started_at_ms: now_epoch_ms_i64(), updated_at_ms: now_epoch_ms_i64(),
            finished_at_ms: None, error: None, foreground_pressure_active: false, held_reason: None,
            resource_policy: "single_flight_32_file_yield_256_file_1ms_checkpoint".into(),
        });
        assert_eq!(tracker.revision, before + 1);
        assert_eq!((tracker.hydration.files_completed, tracker.hydration.bytes_completed), (Some(12), Some(3_000)));
        assert_eq!(tracker.hydration.provider_revision, Some(7));
        assert_eq!(tracker.hydration.admission_state, "checkpointed_active");
        assert!(tracker.hydration.provider_progress_fresh);
    }
}
