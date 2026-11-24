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

pub(super) fn resolve(
    paths: &AppPaths,
    job_id: Option<&str>,
    output_dir: Option<&str>,
    output_subdir: Option<&str>,
) -> Result<PathBuf> {
    let requested = requested_directory(paths, output_dir, output_subdir)?;
    let fallback = paths.host_download_dir();
    let (attempt_no, previous) = if let Some(job_id) = job_id {
        let conn = db::open_readonly(paths)?;
        conn.query_row("SELECT attempt_no, params_json FROM job WHERE id=?1", [job_id], |row| {
            let attempt_no = row.get::<_, u32>(0)?;
            let params = row.get::<_, String>(1)?;
            let previous = serde_json::from_str::<serde_json::Value>(&params).ok()
                .and_then(|value| serde_json::from_value::<DownloadDestination>(value["destination_resolution"].clone()).ok());
            Ok((attempt_no, previous))
        })?
    } else {
        (0, None)
    };
    let ensure = |target: &Path| -> Result<PathBuf> {
        let target = resolve_download_target_alias(paths, target)?;
        ensure_download_destination(&target)?;
        Ok(target)
    };
    let selected = match previous.filter(|previous| previous.attempt_no == attempt_no
        && previous.requested_dir == requested.to_string_lossy()) {
        Some(mut previous) => {
            // Reuse the attempt destination, recording its current physical alias projection.
            match ensure(Path::new(&previous.actual_dir)) {
                Ok(actual) => {
                    previous.actual_dir = actual.to_string_lossy().into_owned();
                    previous.host_downloads = actual.starts_with(&fallback);
                    previous
                }
                Err(error) if !previous.host_downloads && is_destination_unreachable_error(&error.to_string()) => {
                    select_destination(&requested, &fallback, attempt_no, ensure)?
                }
                Err(error) => return Err(error),
            }
        }
        None => select_destination(&requested, &fallback, attempt_no, ensure)?,
    };
    if let Some(job_id) = job_id {
        let payload = serde_json::to_string(&selected)?;
        let conn = db::write_context(paths)?;
        let changed = conn.execute(
            "UPDATE job SET params_json=json_set(params_json,'$.destination_resolution',json(?1)) WHERE id=?2 AND attempt_no=?3",
            params![payload, job_id, attempt_no],
        )?;
        if changed != 1 {
            return Err(EngineError::InstallFailed("download attempt changed while choosing its destination".into()));
        }
        drop(conn);
        if selected.fallback_reason.is_some() {
            crate::job_activity::note(paths, job_id, "Configured destination unavailable. Saving to Host Downloads; subscription and duplicate tracking are retained.");
            log_line(paths, job_id, "warn", "download_destination_fallback", serde_json::to_value(&selected)?)?;
        }
    }
    Ok(PathBuf::from(selected.actual_dir))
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

    #[test]
    fn wp0341_recorded_destination_uses_and_persists_the_validated_alias_projection() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(root.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let original = root.path().join("old_archive");
        let moved = root.path().join("new_archive");
        std::fs::create_dir_all(&original).unwrap();
        std::fs::create_dir_all(&moved).unwrap();
        let previous = DownloadDestination {
            requested_dir: original.to_string_lossy().into_owned(), actual_dir: original.to_string_lossy().into_owned(),
            host_downloads: false, fallback_reason: None, attempt_no: 1,
        };
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,attempt_no) VALUES('alias-job','download_direct_url','running',0,?1,1,'',1)",
                [serde_json::json!({"url":"https://example.com/video","output_dir":previous.requested_dir,"destination_resolution":previous}).to_string()]).unwrap();
        }
        let aliases = root_rebind::RootAliasesConfig { schema_version: 1, aliases: vec![root_rebind::RootAliasRecord {
            id: "fixture".into(), from_root: original.to_string_lossy().into_owned(), to_root: moved.to_string_lossy().into_owned(),
            verified_at_ms: 1, status: "active".into(), receipt_path: "fixture.json".into(),
        }] };
        persistence::atomic_write_text(&paths.root_aliases_config_path(), &serde_json::to_string(&aliases).unwrap()).unwrap();
        assert_eq!(resolve(&paths,Some("alias-job"),Some(&original.to_string_lossy()),None).unwrap(),moved);
        let conn = db::open_readonly(&paths).unwrap();
        let actual: String = conn.query_row("SELECT json_extract(params_json,'$.destination_resolution.actual_dir') FROM job WHERE id='alias-job'",[],|row|row.get(0)).unwrap();
        assert_eq!(actual,moved.to_string_lossy());
    }
}
