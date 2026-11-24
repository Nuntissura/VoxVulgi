use std::{collections::BTreeMap, fs};
use std::path::{Component, Path, PathBuf};

use crate::paths::AppPaths;
use crate::surreal_desktop_asr::{check_canceled, safe_item_directory_name};
use crate::surreal_desktop_dub::DesktopDubArtifact;
use crate::surreal_desktop_localization::{
    identifier_binding, localization_media_input, localization_preview_profile_path, localization_profile_file,
    localization_runtime_file, ordinary_path, profile_root, reject_reparse, self_contained_profile,
    strip_profile_prefix,
};
use crate::surreal_trial::SurrealTrial;
use crate::{jobs, persistence, subtitle_tracks::SubtitleTrackRow, subtitles, EngineError};

pub enum SubtitleExportFormat {
    Srt,
    Vtt,
}

pub fn export_subtitle_document(
    paths: &AppPaths,
    document: &subtitles::SubtitleDocument,
    output: &str,
    format: SubtitleExportFormat,
) -> Result<(), String> {
    let (extension, text) = match format {
        SubtitleExportFormat::Srt => ("srt", subtitles::render_srt(document)),
        SubtitleExportFormat::Vtt => ("vtt", subtitles::render_vtt(document)),
    };
    let text = text.map_err(|error| error.to_string())?;
    let output = export_destination(paths, output, extension)?;
    persistence::atomic_write_text(&output, &text).map_err(|error| error.to_string())
}

impl SurrealTrial {
    pub fn desktop_export_source_mkv(
        &self,
        paths: &AppPaths,
        item_id: &str,
        output: &str,
    ) -> Result<u64, String> {
        let source = self.desktop_localization_media_path(item_id)?;
        let source = localization_media_input(paths, &source)?;
        export_mkv(paths, &source, output)
    }

    pub fn desktop_export_preview_mkv(
        &self,
        paths: &AppPaths,
        item_id: &str,
        output: &str,
    ) -> Result<u64, String> {
        let item_id = safe_item_directory_name(item_id).map_err(|error| error.to_string())?;
        let row = self.desktop_localization_home_rows(&[item_id.to_owned()])?
            .pop().ok_or("Missing Localization Studio item")?;
        let source = match localization_preview_profile_path(paths, item_id, row.preview)? {
            Some(path) => path,
            None => historical_preview_path(paths, item_id)?,
        };
        export_mkv(paths, &source, output)
    }
}

pub(crate) fn write_dub_export_pack(
    store: &SurrealTrial, paths: &AppPaths, item_id: &str, artifacts: &[DesktopDubArtifact],
    directory: &Path, canceled: &impl Fn() -> bool,
) -> crate::Result<(PathBuf, Vec<SubtitleTrackRow>)> {
    let item = store.desktop_get_library_items(&[item_id.to_owned()]).map_err(EngineError::InstallFailed)?
        .pop().ok_or_else(|| EngineError::InstallFailed("Localization item not found".into()))?;
    let job_rows = store.localization_query(
        "LET $item = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
         SELECT vv_id AS id, type, status, progress, error, created_at_ms, started_at_ms,
            finished_at_ms, params_json FROM job WHERE item_id=$item ORDER BY created_at_ms, id;",
        identifier_binding(item_id),
    ).map_err(EngineError::InstallFailed)?;
    let mut files = BTreeMap::<String, PathBuf>::new();
    let mut add = |name, path| { files.insert(name, path); };
    let background = artifacts.iter().filter(|artifact| artifact.kind == "background")
        .find(|artifact| artifact.backend.as_deref() == Some("demucs"))
        .or_else(|| artifacts.iter().find(|artifact| artifact.kind == "background"));
    if let Some(background) = background {
        add("separation/background.wav".into(), PathBuf::from(&background.path));
        if let Some(vocals) = background.files.iter().find(|file| file.kind == "vocals_stem") {
            add("separation/vocals.wav".into(), PathBuf::from(&vocals.path));
        }
    }
    for artifact in artifacts {
        let root = if artifact.variant_key.is_empty() {
            "dub_preview".into()
        } else {
            format!("alternates/{}", artifact.variant_key)
        };
        match artifact.kind.as_str() {
            "mix" => {
                add(format!("{root}/mix_dub_preview_v1.wav"), PathBuf::from(&artifact.path));
                for file in &artifact.files {
                    let name = match file.kind.as_str() {
                        "speech_stem" => "speech_dub_preview_v1.wav",
                        "timing_report" => "timing_fit_report.json",
                        _ => continue,
                    };
                    add(format!("{root}/{name}"), PathBuf::from(&file.path));
                }
            }
            "mux" => add(format!("{root}/mux_dub_preview_v1.mkv"), PathBuf::from(&artifact.path)),
            "qc" => {
                if let Some(track) = artifact.source_track_id.as_deref()
                    .and_then(|track| safe_item_directory_name(track).ok()) {
                    let filename = if artifact.variant_key.is_empty() {
                        format!("qc_report_v1_{track}.json")
                    } else {
                        format!("qc_report_v1_{track}_{}.json", artifact.variant_key)
                    };
                    add(format!("qc/{filename}"), PathBuf::from(&artifact.path));
                }
            }
            _ => {}
        }
    }
    let mut latest = BTreeMap::new();
    for track in store.desktop_localization_tracks(item_id).map_err(EngineError::InstallFailed)? {
        let safe_component = |value: &str| !value.is_empty()
            && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if !safe_component(&track.kind) || !safe_component(&track.lang) { continue; }
        let key = (track.kind.clone(), track.lang.clone());
        let version = track.version;
        let entry: &mut SubtitleTrackRow = latest.entry(key).or_insert_with(|| track.clone());
        if entry.version < version { *entry = track; }
    }
    let mut included_tracks = Vec::new();
    for ((kind, lang), track) in latest {
        check_canceled(canceled)?;
        let Ok(path) = localization_profile_file(paths, &track.path) else { continue; };
        let base = format!("subtitles/{kind}.{lang}.v{}", track.version);
        for extension in ["srt", "vtt"] {
            if let Ok(file) = localization_profile_file(paths, &path.with_extension(extension).to_string_lossy()) {
                add(format!("{base}.{extension}"), file);
            }
        }
        add(format!("{base}.json"), path);
        included_tracks.push(track);
    }
    let integrity = crate::tools::pack_integrity_manifest_status(paths).manifest_path;
    if let Ok(path) = localization_runtime_file(paths, &integrity) {
        add("integrity/pack_integrity_manifest.json".into(), path);
    }
    let files = files.into_iter().map(|(name, path)| (path, name)).collect::<Vec<_>>();
    let output = directory.join("export_pack_v1.zip");
    jobs::write_localization_export_archive(&item, &files, job_rows, &output, canceled)?;
    Ok((output, included_tracks))
}

fn historical_preview_path(paths: &AppPaths, item_id: &str) -> Result<PathBuf, String> {
    let directory = paths.derived_item_dir(item_id).join("dub_preview");
    for name in ["mux_dub_preview_v1.mkv", "mux_dub_preview_v1.mp4"] {
        let file = directory.join(name);
        match fs::symlink_metadata(&file) {
            Ok(_) => return localization_profile_file(paths, &file.to_string_lossy()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("No playable muxed preview source was found".into())
}

fn export_mkv(paths: &AppPaths, source: &Path, output: &str) -> Result<u64, String> {
    for tool in [paths.ffmpeg_cmd(), paths.ffprobe_cmd()] {
        localization_runtime_file(paths, &tool.to_string_lossy())
            .map_err(|error| format!("Bundled FFmpeg tools are unavailable: {error}"))?;
    }
    let destination = export_destination(paths, output, "mkv")?;
    // The source may be named through a drive alias or share path, so compare both the given
    // and the canonical spellings before anything is written.
    let canonical_source = fs::canonicalize(source).ok();
    if fs::canonicalize(&destination).is_ok_and(|existing| {
        let existing = ordinary_path(&existing).to_string_lossy();
        existing.eq_ignore_ascii_case(&ordinary_path(source).to_string_lossy())
            || canonical_source.as_deref().is_some_and(|canonical| {
                existing.eq_ignore_ascii_case(&ordinary_path(canonical).to_string_lossy())
            })
    }) {
        return Err("Choose a different destination from the source media".into());
    }
    jobs::export_isolated_managed_video_as_mkv(paths, source, &destination)
        .map_err(|error| error.to_string())?;
    fs::metadata(destination).map(|metadata| metadata.len()).map_err(|error| error.to_string())
}

fn export_destination(paths: &AppPaths, output: &str, extension: &str) -> Result<PathBuf, String> {
    let requested = Path::new(output.trim());
    if requested.extension().and_then(|value| value.to_str())
        .is_none_or(|value| !value.eq_ignore_ascii_case(extension))
    {
        return Err(format!("Export destination must end in .{extension}"));
    }
    if !self_contained_profile(paths) {
        return installed_export_destination(requested);
    }
    let root = profile_root(paths)?;
    let relative = strip_profile_prefix(requested, &root)
        .ok_or("Export destination is outside the isolated profile")?;
    let mut components = relative.components().peekable();
    let mut output = root;
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return Err("Invalid export destination".into());
        };
        #[cfg(windows)]
        if part.to_string_lossy().contains(':') {
            return Err("Export destination cannot use a Windows alternate data stream".into());
        }
        output.push(part);
        if components.peek().is_none() {
            match fs::symlink_metadata(&output) {
                Ok(_) if !reject_reparse(&output)?.is_file() => {
                    return Err("Export destination is not a regular file".into());
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.to_string());
                }
                _ => {}
            }
            return Ok(output);
        }
        match fs::create_dir(&output) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
        if !reject_reparse(&output)?.is_dir() {
            return Err("Export destination parent is not a directory".into());
        }
    }
    Err("Choose an export file".into())
}

/// The installed profile exports to the file the user chose, as the SQLite build does. The
/// destination must be an absolute, plain file path; an existing folder is never replaced.
fn installed_export_destination(requested: &Path) -> Result<PathBuf, String> {
    if !requested.is_absolute() {
        return Err("Choose an absolute export destination".into());
    }
    for component in requested.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {}
            Component::Normal(part) => {
                #[cfg(windows)]
                if part.to_string_lossy().contains(':') {
                    return Err("Export destination cannot use a Windows alternate data stream".into());
                }
                #[cfg(not(windows))]
                let _ = part;
            }
            _ => return Err("Invalid export destination".into()),
        }
    }
    match fs::metadata(requested) {
        Ok(metadata) if !metadata.is_file() => Err("Export destination is not a regular file".into()),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(requested.to_path_buf()),
    }
}
