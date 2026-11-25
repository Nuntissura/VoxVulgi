use super::*;
use crate::surreal_desktop_asr::check_canceled;
use crate::surreal_desktop_localization::{
    localization_profile_file, localization_runtime_file, localization_runtime_root, ordinary_path, profile_root,
    reject_reparse,
};

pub(crate) const OPENVOICE_SCRIPT: &str = include_str!("../resources/tooling/voxvulgi_openvoice_render.py");

pub(crate) struct RenderedVoice {
    pub manifest_path: PathBuf,
    pub manifest: serde_json::Value,
}

pub(crate) struct IsolatedVoiceRender<'a> {
    pub item_id: &'a str,
    pub track_id: &'a str,
    pub document: &'a subtitles::SubtitleDocument,
    pub settings: Vec<speakers::ItemSpeakerSetting>,
    pub plan: Option<voice_plans::ItemVoicePlan>,
    pub pipeline: &'a LocalizationPipelineOptions,
    pub directory: &'a Path,
}

pub(crate) fn render_isolated_voice(
    paths: &AppPaths,
    render: IsolatedVoiceRender<'_>,
    canceled: &impl Fn() -> bool,
) -> Result<RenderedVoice> {
    let backend = isolated_managed_backend(paths, render.plan.as_ref(), render.pipeline)?;
    let mut settings: HashMap<_, _> = render.settings.into_iter().map(|setting| {
        (setting.speaker_key, SpeakerRenderSettings {
            voice_id: setting.tts_voice_id,
            primary_profile_path: setting.tts_voice_profile_path,
            profile_paths: setting.tts_voice_profile_paths,
            style_preset: setting.style_preset,
            prosody_preset: setting.prosody_preset,
            pronunciation_overrides: setting.pronunciation_overrides,
            render_mode: setting.render_mode,
            subtitle_prosody_mode: setting.subtitle_prosody_mode,
        })
    }).collect();
    apply_speaker_overrides(&mut settings, &render.pipeline.speaker_overrides);
    let segments = render.directory.join("segments");
    let bases = render.directory.join("base_segments");
    std::fs::create_dir(&segments)?;
    std::fs::create_dir(&bases)?;
    let mut request = build_voice_render_request(
        render.document, &settings, ordinary_path(&segments), ordinary_path(&bases),
    );
    if request.is_empty() {
        return Err(EngineError::InstallFailed("Voice rendering needs at least one usable subtitle cue".into()));
    }
    let mut seen = HashSet::new();
    for segment in &mut request {
        if !seen.insert(segment.index) || segment.start_ms < 0 || segment.end_ms <= segment.start_ms {
            return Err(EngineError::InstallFailed("Voice rendering received duplicate or invalid subtitle cue timing".into()));
        }
        for reference in segment.tts_voice_profile_path.iter_mut().chain(&mut segment.tts_voice_profile_paths) {
            let owned = localization_profile_file(paths, reference).map_err(EngineError::InstallFailed)?;
            *reference = ordinary_path(&owned).to_string_lossy().into_owned();
        }
    }

    let request_path = render.directory.join("voice_render_request.json");
    let report_path = render.directory.join("voice_render_report.json");
    std::fs::write(&request_path, serde_json::to_vec_pretty(&request)?)?;
    let mut command = if backend == "cosyvoice" {
        let python = verify_isolated_voice_venv(paths, &paths.python_cosyvoice_venv_dir())?;
        let script = runtime_file(paths, &paths.cosyvoice_backend_dir().join("voxvulgi_cosyvoice_render.py"))?;
        let model_dir = runtime_directory(paths, &paths.cosyvoice_model_parent_dir())?;
        let mut command = cmd::command(python);
        command.args(["-I", "-B", "-u"]).arg(ordinary_path(&script))
            .arg("--model-dir").arg(ordinary_path(&model_dir)).args(["--backend", "cosyvoice"]);
        command
    } else {
        let python = verify_isolated_voice_venv(paths, &paths.python_venv_dir())?;
        let model_dir = runtime_directory(paths, &paths.python_models_dir().join("openvoice_v2"))?;
        for file in ["converter/config.json", "converter/checkpoint.pth"] {
            runtime_file(paths, &model_dir.join(file))?;
        }
        let kokoro = &crate::pinned_dependency_manifest::manifest().tts_neural_local_v1.kokoro_model;
        let cache_repo = format!("models--{}", kokoro.repo_id.replace('/', "--"));
        let snapshot = paths.huggingface_cache_dir().join("hub").join(cache_repo)
            .join("snapshots").join(&kokoro.revision);
        let snapshot = runtime_directory(paths, &snapshot)?;
        for file in &kokoro.files {
            runtime_file(paths, &snapshot.join(&file.filename))?;
        }
        let script = render.directory.join("voxvulgi_openvoice_render.py");
        std::fs::write(&script, OPENVOICE_SCRIPT)?;
        let ffmpeg = runtime_file(paths, &paths.ffmpeg_bin_path())?;
        let mut command = cmd::command(python);
        command.args(["-I", "-B", "-u"]).arg(ordinary_path(&script))
            .arg("--models-dir").arg(ordinary_path(&model_dir)).arg("--ffmpeg").arg(ordinary_path(&ffmpeg))
            .arg("--kokoro-snapshot").arg(ordinary_path(&snapshot));
        command
    };
    command.arg("--request").arg(ordinary_path(&request_path)).arg("--report").arg(ordinary_path(&report_path))
        .env("USE_TORCH", "1").env("USE_TF", "0").env("FORCE_TF_AVAILABLE", "0");
    isolated_voice_env(paths, render.directory, &mut command)?;
    owned_voice_output(&mut command, "local voice render", canceled)?;

    let report: VoiceCloneReport = serde_json::from_slice(&std::fs::read(&report_path)?)?;
    let valid_segment = request.iter().any(|segment| {
        std::fs::metadata(&segment.out_path).is_ok_and(|meta| meta.is_file() && meta.len() > 44)
    });
    if !valid_segment {
        let detail = report.segments.iter().filter_map(|segment| segment.error.as_deref())
            .take(3).collect::<Vec<_>>().join(" | ");
        return Err(EngineError::InstallFailed(format!("Voice rendering produced no usable audio: {detail}")));
    }
    for segment in &request {
        let output = Path::new(&segment.out_path);
        if output.exists() { owned_file(paths, output)?; }
    }
    let manifest = build_voice_manifest(render.document, &settings, &segments, &report,
        &backend, render.item_id, render.track_id);
    let manifest = serde_json::to_value(manifest)?;
    let manifest_path = render.directory.join("manifest.json");
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
    check_canceled(canceled)?;
    Ok(RenderedVoice { manifest_path, manifest })
}

fn isolated_managed_backend(
    paths: &AppPaths,
    plan: Option<&voice_plans::ItemVoicePlan>,
    pipeline: &LocalizationPipelineOptions,
) -> Result<String> {
    let explicit = pipeline.tts_backend_id.as_deref().map(|raw| {
        canonical_managed_dub_backend_id(raw).ok_or_else(|| EngineError::InstallFailed(
            format!("Unsupported managed voice backend {raw}; choose OpenVoice or CosyVoice")))
    }).transpose()?;
    let requested = explicit.or_else(|| plan.and_then(|plan| {
        plan.preferred_backend_id.as_deref().and_then(canonical_managed_dub_backend_id)
            .or_else(|| plan.fallback_backend_id.as_deref().and_then(canonical_managed_dub_backend_id))
    }));
    if requested.as_deref() == Some("cosyvoice") || requested.is_none() {
        if verify_isolated_voice_venv(paths, &paths.python_cosyvoice_venv_dir()).is_ok()
            && runtime_directory(paths, &paths.cosyvoice_backend_dir()).is_ok()
            && runtime_directory(paths, &paths.cosyvoice_model_parent_dir()).is_ok()
        {
            let status = tools::cosyvoice_pack_status(paths);
            if status.installed { return Ok("cosyvoice".into()); }
            if requested.is_some() { return Err(EngineError::InstallFailed(status.status_detail)); }
        } else if requested.is_some() {
            return Err(EngineError::InstallFailed("The pinned CosyVoice pack is not installed for this profile".into()));
        }
    }
    verify_isolated_voice_venv(paths, &paths.python_venv_dir())?;
    let status = tools::tts_voice_preserving_local_v1_pack_status(paths);
    if !status.installed { return Err(EngineError::InstallFailed(status.status_detail)); }
    Ok("openvoice_v2".into())
}

/// Whether the voice backend a dub of this item would render with is installed in this runtime:
/// the answer of the renderer's own backend selection, so a run is sent to voice setup exactly
/// when its dub stage would otherwise fail on a missing voice pack.
pub(crate) fn managed_voice_backend_installed(paths: &AppPaths, plan: Option<&voice_plans::ItemVoicePlan>) -> bool {
    #[cfg(test)]
    if let Some(installed) = VOICE_BACKEND_INSTALLED_FOR_TEST.with(std::cell::Cell::get) {
        return installed;
    }
    isolated_managed_backend(paths, plan, &LocalizationPipelineOptions::default()).is_ok()
}

#[cfg(test)]
thread_local! {
    /// A store test decides the answer for its own thread; no voice pack can be installed there.
    pub(crate) static VOICE_BACKEND_INSTALLED_FOR_TEST: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

pub(crate) fn owned_voice_output(
    command: &mut std::process::Command,
    tool: &str,
    canceled: &impl Fn() -> bool,
) -> Result<()> {
    check_canceled(canceled)?;
    let output = cmd::run_owned_output(command, Duration::from_secs(PYTHON_MODEL_JOB_TIMEOUT_SECS), canceled);
    check_canceled(canceled)?;
    let output = output?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<_> = stderr.lines().rev().take(12).collect();
        return Err(EngineError::ExternalToolFailed {
            tool:tool.into(), code:output.status.code(),
            stderr:tail.into_iter().rev().collect::<Vec<_>>().join("\n"),
        });
    }
    Ok(())
}

pub(crate) fn isolated_voice_env(
    paths: &AppPaths,
    directory: &Path,
    command: &mut std::process::Command,
) -> Result<()> {
    let cache = paths.huggingface_cache_dir();
    let huggingface = match std::fs::symlink_metadata(&cache) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let owned_cache = directory.join("huggingface");
            std::fs::create_dir(&owned_cache)?;
            owned_cache
        }
        _ => runtime_directory(paths, &cache)?,
    };
    let directory = ordinary_path(directory);
    let huggingface = ordinary_path(&huggingface);
    command.current_dir(directory)
        .env_remove("PYTHONPATH").env_remove("PYTHONHOME")
        .env("PYTHONNOUSERSITE", "1").env("PYTHONDONTWRITEBYTECODE", "1")
        .env("HF_HUB_OFFLINE", "1").env("TRANSFORMERS_OFFLINE", "1")
        .env("HF_HOME", huggingface).env("HUGGINGFACE_HUB_CACHE", huggingface.join("hub"))
        .env("XDG_CACHE_HOME", directory.join("cache")).env("NUMBA_CACHE_DIR", directory.join("numba"))
        .env("TORCH_HOME", directory.join("torch")).env("MPLCONFIGDIR", directory.join("matplotlib"));
    for key in ["OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS", "NUMEXPR_NUM_THREADS", "NUMBA_NUM_THREADS"] {
        command.env(key, "4");
    }
    Ok(())
}

pub(crate) fn verify_isolated_voice_venv(paths: &AppPaths, venv: &Path) -> Result<PathBuf> {
    if !cfg!(windows) {
        return Err(EngineError::InstallFailed("The pinned offline voice pack is available for Windows".into()));
    }
    if paths.managed_offline() {
        // The managed runtime ships self-contained interpreters: no venv config or Scripts folder.
        let python = runtime_file(paths, &venv.join("python.exe"))?;
        return Ok(ordinary_path(&python).to_path_buf());
    }
    let config = std::fs::read_to_string(runtime_file(paths, &venv.join("pyvenv.cfg"))?)?;
    let home = config.lines().filter_map(|line| line.split_once('='))
        .find_map(|(key, value)| (key.trim() == "home").then(|| value.trim()))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| EngineError::InstallFailed("The voice venv has no isolated portable Python home".into()))?;
    runtime_file(paths, &Path::new(home).join("python.exe"))?;
    let python = runtime_file(paths, &venv.join("Scripts/python.exe"))?;
    Ok(ordinary_path(&python).to_path_buf())
}

/// Derived outputs, subtitle tracks and reference audio: always inside the profile.
pub(crate) fn owned_file(paths: &AppPaths, path: &Path) -> Result<PathBuf> {
    localization_profile_file(paths, &path.to_string_lossy()).map_err(EngineError::InstallFailed)
}

/// Tools, interpreters and models: inside the profile or the installed runtime generation.
pub(crate) fn runtime_file(paths: &AppPaths, path: &Path) -> Result<PathBuf> {
    localization_runtime_file(paths, &path.to_string_lossy()).map_err(EngineError::InstallFailed)
}

pub(crate) fn runtime_directory(paths: &AppPaths, directory: &Path) -> Result<PathBuf> {
    let (mut current, relative) = localization_runtime_root(paths, directory)
        .map_err(|_| EngineError::InstallFailed("The local runtime directory is outside the profile and its runtime".into()))?;
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(EngineError::InstallFailed("Invalid local runtime directory".into()));
        };
        current.push(name);
        if !reject_reparse(&current).map_err(EngineError::InstallFailed)?.is_dir() {
            return Err(EngineError::InstallFailed("The local runtime directory is not a directory".into()));
        }
    }
    Ok(current)
}

pub(crate) fn owned_directory(paths: &AppPaths, directory: &Path) -> Result<PathBuf> {
    let root = profile_root(paths).map_err(EngineError::InstallFailed)?;
    let directory = crate::surreal_desktop_localization::ordinary_path(directory);
    let relative = directory.strip_prefix(crate::surreal_desktop_localization::ordinary_path(&root))
        .map_err(|_| EngineError::InstallFailed("The local runtime directory is outside the isolated profile".into()))?;
    let mut current = root;
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(EngineError::InstallFailed("Invalid local runtime directory".into()));
        };
        current.push(name);
        if !reject_reparse(&current).map_err(EngineError::InstallFailed)?.is_dir() {
            return Err(EngineError::InstallFailed("The local runtime directory is not a directory".into()));
        }
    }
    Ok(current)
}

#[derive(Serialize)]
pub(crate) struct TtsRequestSegment {
    pub(crate) index: u32,
    #[serde(default)]
    pub(crate) speaker: Option<String>,
    #[serde(default)]
    pub(crate) voice_id: Option<String>,
    #[serde(default)]
    pub(crate) tts_voice_profile_path: Option<String>,
    #[serde(default)]
    pub(crate) tts_voice_profile_paths: Vec<String>,
    #[serde(default)]
    pub(crate) render_mode: Option<String>,
    pub(crate) start_ms: i64,
    pub(crate) end_ms: i64,
    pub(crate) text: String,
    pub(crate) base_out_path: String,
    pub(crate) out_path: String,
}


pub(super) fn build_voice_render_request(
    doc: &subtitles::SubtitleDocument,
    speaker_settings_by_key: &HashMap<String, SpeakerRenderSettings>,
    segments_dir: &Path,
    base_segments_dir: &Path,
) -> Vec<TtsRequestSegment> {
    let mut request: Vec<TtsRequestSegment> = Vec::new();
    for seg in &doc.segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        let speaker = seg
            .speaker
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let render_settings = speaker
            .as_ref()
            .and_then(|k| speaker_settings_by_key.get(k))
            .cloned()
            .unwrap_or_default();
        let voice_id = render_settings.voice_id.clone();
        let render_mode = render_settings.render_mode.clone();
        let use_voice_preserving = render_mode.as_deref() != Some("standard_tts");
        let tts_voice_profile_path = if use_voice_preserving {
            render_settings.primary_profile_path.clone()
        } else {
            None
        };
        let tts_voice_profile_paths = if use_voice_preserving {
            render_settings.profile_paths.clone()
        } else {
            Vec::new()
        };
        let text = prepare_tts_text(text, &render_settings);
        let base_out_path = base_segments_dir.join(format!("seg_{:04}.wav", seg.index));
        let out_path = segments_dir.join(format!("seg_{:04}.wav", seg.index));
        request.push(TtsRequestSegment {
            index: seg.index,
            speaker,
            voice_id,
            tts_voice_profile_path,
            tts_voice_profile_paths,
            render_mode,
            start_ms: seg.start_ms,
            end_ms: seg.end_ms,
            text,
            base_out_path: base_out_path.to_string_lossy().to_string(),
            out_path: out_path.to_string_lossy().to_string(),
        });
    }
    request
}

#[derive(Serialize)]
struct TtsManifestSegment {
    index: u32,
    start_ms: i64,
    end_ms: i64,
    speaker: Option<String>,
    #[serde(default)]
    tts_voice_profile_path: Option<String>,
    #[serde(default)]
    tts_voice_profile_paths: Vec<String>,
    #[serde(default)]
    render_mode: Option<String>,
    text: String,
    audio_path: Option<String>,
    audio_exists: bool,
    #[serde(default)]
    voice_clone_intent: Option<VoiceCloneIntent>,
    #[serde(default)]
    voice_clone_outcome: Option<VoiceCloneSegmentOutcome>,
    #[serde(default)]
    voice_clone_error: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct TtsManifest {
    schema_version: u32,
    backend: String,
    item_id: String,
    track_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice_clone_outcome: Option<VoiceCloneRunOutcome>,
    #[serde(default)]
    voice_clone_requested_segments: usize,
    #[serde(default)]
    voice_clone_converted_segments: usize,
    #[serde(default)]
    voice_clone_fallback_segments: usize,
    #[serde(default)]
    voice_clone_standard_tts_segments: usize,
    segments: Vec<TtsManifestSegment>,
}


pub(super) fn build_voice_manifest(
    doc: &subtitles::SubtitleDocument,
    speaker_settings_by_key: &HashMap<String, SpeakerRenderSettings>,
    segments_dir: &Path,
    report: &VoiceCloneReport,
    backend: &str,
    item_id: &str,
    track_id: &str,
) -> TtsManifest {
    let clone_summary = summarize_voice_clone_report(report);
    let report_segments_by_index = report
        .segments
        .iter()
        .map(|segment| (segment.index, segment))
        .collect::<HashMap<_, _>>();
    let mut manifest_segments: Vec<TtsManifestSegment> = Vec::new();
    for seg in &doc.segments {
        let audio_path = segments_dir.join(format!("seg_{:04}.wav", seg.index));
        let exists = audio_path.exists();
        let speaker = seg
            .speaker
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let render_settings = speaker
            .as_ref()
            .and_then(|k| speaker_settings_by_key.get(k))
            .cloned()
            .unwrap_or_default();
        let render_mode = render_settings.render_mode.clone();
        let use_voice_preserving = render_mode.as_deref() != Some("standard_tts");
        let tts_voice_profile_path = if use_voice_preserving {
            render_settings.primary_profile_path.clone()
        } else {
            None
        };
        let tts_voice_profile_paths = if use_voice_preserving {
            render_settings.profile_paths.clone()
        } else {
            Vec::new()
        };
        let report_segment = report_segments_by_index.get(&seg.index);
        manifest_segments.push(TtsManifestSegment {
            index: seg.index,
            start_ms: seg.start_ms,
            end_ms: seg.end_ms,
            speaker,
            tts_voice_profile_path,
            tts_voice_profile_paths,
            render_mode: render_mode.clone(),
            text: prepare_tts_text(&seg.text, &render_settings),
            audio_path: if exists {
                Some(audio_path.to_string_lossy().to_string())
            } else {
                None
            },
            audio_exists: exists,
            voice_clone_intent: report_segment
                .and_then(|value| value.voice_clone_intent.clone())
                .or_else(|| {
                    Some(voice_clone_intent_for_render_mode(render_mode.as_deref()))
                }),
            voice_clone_outcome: report_segment
                .and_then(|value| value.voice_clone_outcome.clone()),
            voice_clone_error: report_segment.and_then(|value| value.error.clone()),
        });
    }

    TtsManifest {
        schema_version: 1,
        backend: backend.to_owned(),
        item_id: item_id.to_owned(),
        track_id: track_id.to_owned(),
        voice_clone_outcome: clone_summary.outcome,
        voice_clone_requested_segments: clone_summary.clone_requested_segments,
        voice_clone_converted_segments: clone_summary.clone_converted_segments,
        voice_clone_fallback_segments: clone_summary.clone_fallback_segments,
        voice_clone_standard_tts_segments: clone_summary.standard_tts_segments,
        segments: manifest_segments,
    }
}
