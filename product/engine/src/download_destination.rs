use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloadDestination {
    pub requested_dir: String,
    pub actual_dir: String,
    pub host_downloads: bool,
    pub fallback_reason: Option<String>,
    pub attempt_no: u32,
}

fn requested_directory(
    paths: &AppPaths,
    output_dir: Option<&str>,
    output_subdir: Option<&str>,
) -> Result<PathBuf> {
    let explicit = output_dir.map(str::trim);
    if explicit == Some("") || explicit.is_some_and(|path| path.contains('\0')) {
        return Err(EngineError::InstallFailed("output folder path is invalid".into()));
    }
    let mut requested = explicit.map(PathBuf::from).unwrap_or(paths.effective_download_dir()?);
    if !requested.is_absolute() {
        if requested.components().any(|part| matches!(part, std::path::Component::ParentDir | std::path::Component::Prefix(_))) {
            return Err(EngineError::InstallFailed("relative output folder must stay within Host Downloads".into()));
        }
        requested = paths.host_download_dir().join(requested);
    }
    if explicit.is_none() {
        if let Some(subdir) = output_subdir.map(str::trim).filter(|value| !value.is_empty()) {
            if Path::new(subdir).components().any(|part| !matches!(part, std::path::Component::Normal(_))) {
                return Err(EngineError::InstallFailed("download subfolder must be a relative folder name".into()));
            }
            requested.push(subdir);
        }
    }
    Ok(requested)
}

fn select_destination(
    requested: &Path,
    fallback: &Path,
    attempt_no: u32,
    mut ensure: impl FnMut(&Path) -> Result<PathBuf>,
) -> Result<DownloadDestination> {
    let requested_dir = requested.to_string_lossy().into_owned();
    match ensure(requested) {
        Ok(actual) => Ok(DownloadDestination {
            requested_dir,
            actual_dir: actual.to_string_lossy().into_owned(),
            host_downloads: actual.starts_with(fallback),
            fallback_reason: None,
            attempt_no,
        }),
        Err(error) if is_destination_unreachable_error(&error.to_string()) && requested != fallback => {
            let reason = error.to_string();
            let actual = ensure(fallback).map_err(|fallback_error| EngineError::InstallFailed(format!(
                "configured destination unavailable ({reason}); Host Downloads is also unavailable ({fallback_error})"
            )))?;
            Ok(DownloadDestination {
                requested_dir,
                actual_dir: actual.to_string_lossy().into_owned(),
                host_downloads: true,
                fallback_reason: Some(reason),
                attempt_no,
            })
        }
        Err(error) => Err(error),
    }
}

/// WP-0353: destination for an installed SurrealDB worker. Applies the same request, root-alias,
/// bounded reachability and Host Downloads fallback rules as `resolve`. The native job record
/// owns attempt state, so nothing is read from or written to SQLite here.
pub(super) fn resolve_native(
    paths: &AppPaths,
    output_dir: Option<&str>,
    output_subdir: Option<&str>,
    attempt_no: u32,
) -> Result<DownloadDestination> {
    let requested = requested_directory(paths, output_dir, output_subdir)?;
    let fallback = paths.host_download_dir();
    select_destination(&requested, &fallback, attempt_no, |target| {
        let target = resolve_download_target_alias(paths, target)?;
        ensure_download_destination(&target)?;
        Ok(target)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0341_destination_fallback_records_both_paths_and_original_reason() {
        let requested = Path::new("/unavailable/archive");
        let fallback = Path::new("/host/Downloads/VoxVulgi");
        let mut calls = Vec::new();
        let selected = select_destination(requested, fallback, 4, |path| {
            calls.push(path.to_path_buf());
            if path == requested {
                Err(EngineError::InstallFailed(format!("{}: fixture", root_rebind::DESTINATION_NOT_RESPONDING)))
            } else { Ok(path.to_path_buf()) }
        }).unwrap();
        assert_eq!(calls, [requested, fallback]);
        assert_eq!(selected.requested_dir, requested.to_string_lossy());
        assert_eq!(selected.actual_dir, fallback.to_string_lossy());
        assert!(selected.host_downloads);
        assert!(selected.fallback_reason.unwrap().contains("fixture"));
        assert_eq!(selected.attempt_no, 4);
    }

    #[test]
    fn wp0341_destination_does_not_mask_invalid_configuration() {
        let mut calls = 0;
        let result = select_destination(Path::new("/file"), Path::new("/downloads"), 1, |_| {
            calls += 1;
            Err(EngineError::InstallFailed("output path is not a folder".into()))
        });
        assert!(result.unwrap_err().to_string().contains("not a folder"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn wp0341_relative_destination_anchors_to_configured_host_root_not_worktree() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(root.path().join("app"));
        let host = root.path().join("host_downloads");
        persistence::atomic_write_text(&paths.config_dir().join("host_download_dir.txt"), &host.to_string_lossy()).unwrap();
        assert_eq!(requested_directory(&paths, Some("videos"), None).unwrap(), host.join("videos"));
        assert!(requested_directory(&paths, Some("../outside"), None).is_err());
        assert_eq!(paths.default_download_dir(), host);
    }

}
