use super::*;
use super::dub_render::{owned_file, owned_voice_output, runtime_file};
use crate::surreal_desktop_asr::check_canceled;
use crate::surreal_desktop_dub::{DesktopDubMixOptions, DesktopDubMuxOptions};

pub(crate) fn dub_variant_key(label: Option<&str>) -> String {
    localization_preview_variant_key(label)
}

pub(crate) fn clean_dub_requested(pipeline: &LocalizationPipelineOptions) -> bool {
    localization_pipeline_wants_clean_dub(pipeline)
}

pub(crate) struct IsolatedMixResult {
    pub mixed: PathBuf,
    pub speech: PathBuf,
    pub timing: PathBuf,
}

#[derive(Serialize)]
struct FittedCue {
    index: u32,
    start_ms: i64,
    end_ms: i64,
    window_ms: i64,
    duration_ms: Option<i64>,
    required_factor: Option<f32>,
    applied_factor: Option<f32>,
    stretched: bool,
    note: Option<String>,
}

pub(crate) fn render_isolated_mix(
    paths: &AppPaths,
    directory: &Path,
    manifest_path: &Path,
    background: &Path,
    options: &DesktopDubMixOptions,
    canceled: &impl Fn() -> bool,
) -> Result<IsolatedMixResult> {
    let ffmpeg = runtime_file(paths, &paths.ffmpeg_bin_path())?;
    runtime_file(paths, &paths.ffprobe_bin_path())?;
    let manifest: TtsPreviewManifest = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    let mut fitted = Vec::new();
    let mut clips = Vec::new();
    let timing = options.timing_fit_enabled.unwrap_or(false);
    let min = options.timing_fit_min_factor.unwrap_or(0.85).clamp(0.5, 1.0);
    let max = options.timing_fit_max_factor.unwrap_or(1.25).clamp(1.0, 3.0);
    let mut seen = HashSet::new();
    for segment in manifest.segments {
        check_canceled(canceled)?;
        let Some(audio_path) = segment.audio_path.as_deref().filter(|_| segment.audio_exists) else { continue };
        if segment.start_ms < 0 || segment.end_ms <= segment.start_ms || !seen.insert(segment.index) {
            return Err(EngineError::InstallFailed("Invalid or repeated cue in the rendered voice manifest".into()));
        }
        let audio_path = owned_file(paths, Path::new(audio_path))?;
        if audio_path.parent().and_then(Path::parent) != manifest_path.parent() {
            return Err(EngineError::InstallFailed("A rendered cue is outside its committed voice artifact".into()));
        }
        let window_ms = segment.end_ms - segment.start_ms;
        let duration_ms = if timing { ffmpeg::probe_isolated_import(paths, &audio_path)?.duration_ms } else { None };
        let required_factor = duration_ms.filter(|duration| *duration > 0).map(|duration| duration as f32 / window_ms as f32);
        let applied_factor = required_factor.filter(|factor| *factor > 1.0).map(|factor| factor.clamp(min, max));
        fitted.push(FittedCue {
            index:segment.index, start_ms:segment.start_ms, end_ms:segment.end_ms, window_ms,
            duration_ms, required_factor, applied_factor, stretched:applied_factor.is_some_and(|factor| factor > 1.001),
            note: required_factor.filter(|factor| *factor > max).map(|_| "required factor exceeded max; clamped + trimmed".into()),
        });
        clips.push(audio_path);
    }
    if clips.is_empty() {
        return Err(EngineError::InstallFailed("No usable rendered speech was found for this mix".into()));
    }
    let timing_path = directory.join("timing_fit_report.json");
    std::fs::write(&timing_path, serde_json::to_vec_pretty(&fitted)?)?;

    // Keep command sizes bounded without changing the cue offsets for large dubs.
    let speech = directory.join("speech_dub_preview_v1.wav");
    let mut buses = Vec::new();
    for (chunk, (clip_group, cue_group)) in clips.chunks(40).zip(fitted.chunks(40)).enumerate() {
        let target = directory.join(format!("speech_bus_{chunk}.wav"));
        let mut command = cmd::command(&ffmpeg);
        command.args(["-nostdin", "-y", "-v", "error"]);
        let mut filter = String::new();
        for (index, (clip, cue)) in clip_group.iter().zip(cue_group).enumerate() {
            add_local_input(&mut command, clip);
            append_timed_speech_filter(&mut filter, index, index, cue.start_ms, cue.window_ms,
                timing, cue.applied_factor);
        }
        for index in 0..clip_group.len() { filter.push_str(&format!("[s{index}]")); }
        filter.push_str(&format!("amix=inputs={}:duration=longest:dropout_transition=0:normalize=0[out]", clip_group.len()));
        configure_wave_output(&mut command, &filter, &target);
        owned_voice_output(&mut command, "FFmpeg timed speech bus", canceled)?;
        buses.push(target);
    }
    while buses.len() > 1 {
        let mut next = Vec::new();
        for group in buses.chunks(40) {
            let target = directory.join(format!("merged_speech_{}.wav", Uuid::new_v4().simple()));
            let mut command = cmd::command(&ffmpeg);
            command.args(["-nostdin", "-y", "-v", "error"]);
            let mut filter = String::new();
            for (index, input) in group.iter().enumerate() {
                add_local_input(&mut command, input);
                filter.push_str(&format!("[{index}:a]"));
            }
            filter.push_str(&format!("amix=inputs={}:duration=longest:dropout_transition=0:normalize=0[out]", group.len()));
            configure_wave_output(&mut command, &filter, &target);
            owned_voice_output(&mut command, "FFmpeg merged speech bus", canceled)?;
            next.push(target);
        }
        for file in buses { std::fs::remove_file(file)?; }
        buses = next;
    }
    std::fs::rename(&buses[0], &speech)?;
    let mixed = directory.join("mix_dub_preview_v1.wav");
    let mut command = cmd::command(ffmpeg);
    command.args(["-nostdin", "-y", "-v", "error"]);
    add_local_input(&mut command, background);
    add_local_input(&mut command, &speech);
    let mut filter = String::from(concat!(
        "[0:a]aresample=44100,aformat=sample_fmts=fltp:channel_layouts=stereo[bg0];",
        "[1:a]aresample=44100,aformat=sample_fmts=fltp:channel_layouts=stereo[tts0];"
    ));
    append_ducked_mix_filter(&mut filter, options.ducking_strength.unwrap_or(0.6).clamp(0.0, 1.0),
        options.loudness_target_lufs.unwrap_or(-16.0).clamp(-40.0, -5.0));
    configure_wave_output(&mut command, &filter, &mixed);
    owned_voice_output(&mut command, "FFmpeg dub mix", canceled)?;
    Ok(IsolatedMixResult { mixed, speech, timing: timing_path })
}

fn add_local_input(command: &mut std::process::Command, path: &Path) {
    command.args(["-protocol_whitelist", "file,pipe", "-i"]).arg(path);
}

fn configure_wave_output(command: &mut std::process::Command, graph: &str, target: &Path) {
    command.args(["-filter_complex", graph, "-map", "[out]", "-c:a", "pcm_s16le", "-ar", "44100", "-ac", "2"]).arg(target);
}

pub(super) fn append_timed_speech_filter(
    filter: &mut String,
    input: usize,
    label: usize,
    delay_ms: i64,
    window_ms: i64,
    timing: bool,
    factor: Option<f32>,
) {
    filter.push_str(&format!("[{input}:a]aresample=44100,aformat=sample_fmts=fltp:channel_layouts=stereo"));
    if let Some(factor) = factor.filter(|factor| *factor > 1.001) {
        filter.push(',');
        filter.push_str(&atempo_chain_for_factor(factor));
    }
    if timing { filter.push_str(&format!(",atrim=end={:.3}", window_ms as f64 / 1000.0)); }
    filter.push_str(&format!(",adelay={delay_ms}|{delay_ms}[s{label}];"));
}

pub(super) fn append_ducked_mix_filter(filter: &mut String, ducking: f32, loudness: f32) {
    if ducking > 0.001 {
        let threshold = (0.15 - ducking * 0.10).clamp(0.02, 0.25);
        let ratio = (1.0 + ducking * 9.0).clamp(1.0, 20.0);
        filter.push_str(&format!(concat!(
            "[tts0]asplit=2[detector][speech];[detector]apad[detector_padded];",
            "[bg0][detector_padded]sidechaincompress=threshold={threshold:.4}:ratio={ratio:.3}:attack=20:release=250[bgd];",
            "[bgd][speech]amix=inputs=2:duration=first:dropout_transition=0:normalize=0[mix0];"
        ), threshold=threshold, ratio=ratio));
    } else {
        filter.push_str("[bg0][tts0]amix=inputs=2:duration=first:dropout_transition=0:normalize=0[mix0];");
    }
    filter.push_str(&format!("[mix0]loudnorm=I={loudness:.1}:TP=-1.5:LRA=11:linear=true,alimiter=limit=0.98[out]"));
}

pub(crate) struct IsolatedMuxResult {
    pub path: PathBuf,
    pub staging_path: PathBuf,
    pub generation_id: String,
    pub input_sha256: String,
    pub input_json: String,
    pub bytes: u64,
    pub sha256: String,
}

pub(crate) struct IsolatedMux<'a> {
    pub item_id: &'a str,
    pub variant: &'a str,
    pub source: &'a Path,
    pub mixed: &'a Path,
    pub directory: &'a Path,
    pub destination_directory: &'a Path,
    pub tracks: &'a [subtitle_tracks::SubtitleTrackRow],
    pub options: &'a DesktopDubMuxOptions,
    pub clone_outcome: Option<&'a str>,
}

pub(crate) fn render_isolated_mux(
    paths: &AppPaths,
    request: IsolatedMux<'_>,
    canceled: &impl Fn() -> bool,
) -> Result<IsolatedMuxResult> {
    let ffmpeg = runtime_file(paths, &paths.ffmpeg_bin_path())?;
    runtime_file(paths, &paths.ffprobe_bin_path())?;
    let keep_original_audio = request.options.keep_original_audio.unwrap_or(true);
    let dubbed_lang = normalize_lang_tag(request.options.dubbed_audio_lang.as_deref()).unwrap_or_else(|| "eng".into());
    let original_lang = if keep_original_audio {
        let probe = ffmpeg::probe_isolated_import(paths, request.source)?;
        let original = probe.audio_streams.first().ok_or_else(||
            EngineError::InstallFailed("The source has no original audio stream to keep".into()))?;
        normalize_lang_tag(request.options.original_audio_lang.as_deref())
            .or_else(|| normalize_lang_tag(original.language.as_deref()))
    } else {
        normalize_lang_tag(request.options.original_audio_lang.as_deref())
    }.unwrap_or_else(|| "und".into());
    let mut subtitle_inputs = Vec::new();
    let mut subtitle_fingerprints = Vec::new();
    for (kind, title) in [("translated", "English"), ("source", "Original")] {
        let Some(track) = request.tracks.iter().filter(|track| track.kind == kind)
            .max_by_key(|track| (track.version, &track.id)) else { continue };
        let input = owned_file(paths, Path::new(&track.path))?;
        let document = subtitle_tracks::load_document_from_path(&input)?;
        let lang = normalize_lang_tag(Some(&track.lang)).unwrap_or_else(|| "und".into());
        let srt = request.directory.join(format!("mux_subs_{kind}.srt"));
        subtitle_tracks::export_document_srt(&document, &srt)?;
        subtitle_fingerprints.push(MuxSubtitleInputFingerprint {
            track_id:track.id.clone(), track_version:track.version, kind:kind.into(), language:lang.clone(),
            content_sha256:sha256_bytes_hex(&serde_json::to_vec(&document)?),
        });
        subtitle_inputs.push((srt, lang, title.to_owned()));
    }
    let (source_media_bytes, source_media_modified_ns, source_media_sha256) = full_file_identity(request.source)?;
    let fingerprint = MuxInputFingerprint {
        schema_version:3, source_media_path:request.source.to_string_lossy().into_owned(), source_media_bytes,
        source_media_modified_ns, source_media_sha256, dub_audio_sha256:sha256_file_hex(request.mixed)?,
        keep_original_audio, dubbed_audio_language:dubbed_lang.clone(), original_audio_language:original_lang.clone(),
        subtitles:subtitle_fingerprints,
    };
    let (generation_id, input_sha256, input_json) = localization_preview_generation(request.item_id, request.variant, &fingerprint)?;
    let path = localization_preview_artifact_path(request.destination_directory, &generation_id)?;
    let staging_path = request.directory.join("mux_dub_preview_v1.muxing.mkv");
    let dubbed_title = match request.clone_outcome {
        Some("clone_preserved") => "English (AI dub - cloned voice)",
        Some("partial_fallback") => "English (AI dub - partial voice clone)",
        _ => "English (AI dub)",
    };
    let mut command = cmd::command(ffmpeg);
    configure_dub_mkv(&mut command, request.source, request.mixed, &subtitle_inputs,
        keep_original_audio, &dubbed_lang, &original_lang, dubbed_title, &staging_path, true);
    owned_voice_output(&mut command, "FFmpeg localization MKV mux", canceled)?;
    let mut audio_tracks = vec![StreamExpectation { language:Some(dubbed_lang), title:Some(dubbed_title.into()) }];
    if keep_original_audio {
        audio_tracks.push(StreamExpectation { language:Some(original_lang), title:Some("Original audio".into()) });
    }
    let expectations = ManagedMkvExpectations {
        min_audio_streams:audio_tracks.len(), audio_tracks,
        subtitle_tracks:subtitle_inputs.iter().map(|(_, lang, title)| StreamExpectation {
            language:Some(lang.clone()), title:Some(title.clone()),
        }).collect(),
    };
    validate_managed_mkv_output_with_cancel(paths, &staging_path, &expectations, canceled, false)?;
    let identity = published_file_identity(&staging_path)?;
    let _guard = ManagedOutputGuard::acquire(&path)?;
    check_canceled(canceled)?;
    if path.exists() {
        owned_file(paths, &path)?;
        let existing = published_file_identity(&path)?;
        if existing != identity {
            return Err(EngineError::InstallFailed("A different file already occupies this preview generation".into()));
        }
    } else {
        std::fs::rename(&staging_path, &path)?;
    }
    Ok(IsolatedMuxResult { path, staging_path, generation_id, input_sha256, input_json,
        bytes:identity.bytes, sha256:identity.sha256 })
}

pub(super) fn configure_dub_mkv(
    command: &mut std::process::Command,
    source: &Path,
    dub: &Path,
    subtitle_inputs: &[(PathBuf, String, String)],
    keep_original_audio: bool,
    dubbed_lang: &str,
    original_lang: &str,
    dubbed_title: &str,
    output: &Path,
    isolated: bool,
) {
    command.args(["-nostdin", "-y"]);
    for input in [source, dub].into_iter().chain(subtitle_inputs.iter().map(|(path, _, _)| path.as_path())) {
        if isolated { add_local_input(command, input); } else { command.arg("-i").arg(input); }
    }
    command.args(["-map", "0:v:0?", "-map", "1:a:0"]);
    if keep_original_audio { command.args(["-map", "0:a:0?"]); }
    for index in 0..subtitle_inputs.len() { command.args(["-map", &format!("{}:0", index + 2)]); }
    command.args(["-c:v", "copy", "-c:a", "aac", "-b:a", "192k"]);
    if !subtitle_inputs.is_empty() { command.args(["-c:s", "srt"]); }
    command.args(["-metadata:s:a:0", &format!("language={dubbed_lang}"), "-metadata:s:a:0",
        &format!("title={dubbed_title}"), "-disposition:a:0", "default"]);
    if keep_original_audio {
        command.args(["-metadata:s:a:1", &format!("language={original_lang}"), "-metadata:s:a:1",
            "title=Original audio", "-disposition:a:1", "0"]);
    }
    for (index, (_, lang, title)) in subtitle_inputs.iter().enumerate() {
        command.args([format!("-metadata:s:s:{index}"), format!("language={lang}")]);
        command.args([format!("-metadata:s:s:{index}"), format!("title={title}")]);
        command.args([format!("-disposition:s:{index}"), if index == 0 { "default" } else { "0" }.into()]);
    }
    if isolated { command.args(["-fflags", "+bitexact"]); }
    command.arg(output);
}
