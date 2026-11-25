use super::*;

pub(in crate::jobs) fn resolve(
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
