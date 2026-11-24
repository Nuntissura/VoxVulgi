use super::*;

pub fn export_diagnostics_bundle(
    paths: &AppPaths,
    out_path: impl AsRef<Path>,
    app_name: &str,
    app_version: &str,
) -> Result<DiagnosticsBundleResult> {
    paths.ensure_dirs()?;

    let out_path = out_path.as_ref().to_path_buf();
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let retention = jobs::job_log_retention_policy();
    let storage = storage_breakdown(paths)?;
    let models = export_models_inventory(ModelStore::new(paths.clone()).inventory().unwrap_or(
        ModelInventory {
            models_dir: String::new(),
            total_installed_bytes: 0,
            models: Vec::new(),
        },
    ));
    let (db_info, recent_jobs) = export_db_and_jobs(paths, 200)?;
    let recent_failed_jobs: Vec<BundleJobRow> = recent_jobs
        .iter()
        .filter(|row| row.status == "failed")
        .cloned()
        .take(20)
        .collect();

    let config = export_config_summary(paths);

    let manifest = DiagnosticsBundleManifest {
        schema_version: 1,
        created_at_ms: now_ms(),
        app: BundleAppInfo {
            name: app_name.to_string(),
            version: app_version.to_string(),
        },
        engine: BundleEngineInfo {
            version: engine_version().to_string(),
        },
        os: BundleOsInfo {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        },
        storage: storage.clone(),
        models,
        db: db_info,
        jobs: BundleJobsInfo {
            recent_jobs: recent_jobs.clone(),
            recent_failed_jobs: recent_failed_jobs.clone(),
        },
        retention: retention.clone(),
        config,
    };

    let file = std::fs::File::create(&out_path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);

    write_pretty_json_to_zip(&mut zip, "manifest.json", &manifest, options)?;
    write_pretty_json_to_zip(&mut zip, "storage.json", &storage, options)?;

    write_pretty_json_to_zip(&mut zip, "jobs_failed.json", &recent_failed_jobs, options)?;

    add_redacted_failed_job_logs(&mut zip, paths, &retention, &recent_failed_jobs, options)?;

    zip.finish().map_err(zip_err_to_io)?;

    let file_bytes = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(DiagnosticsBundleResult {
        out_path: out_path.to_string_lossy().to_string(),
        file_bytes,
    })
}

fn export_db_and_jobs(
    paths: &AppPaths,
    jobs_limit: usize,
) -> Result<(BundleDbInfo, Vec<BundleJobRow>)> {
    let conn = db::open_readonly(paths)?;

    let schema_version = Some(db::schema_user_version(&conn)?);

    let mut counts = BTreeMap::new();
    for (name, sql) in [
        ("library_item", "SELECT COUNT(*) FROM library_item"),
        ("subtitle_track", "SELECT COUNT(*) FROM subtitle_track"),
        ("job", "SELECT COUNT(*) FROM job"),
        (
            "ingest_provenance",
            "SELECT COUNT(*) FROM ingest_provenance",
        ),
    ] {
        let count: u64 = conn.query_row(sql, [], |row| row.get::<_, i64>(0))? as u64;
        counts.insert(name.to_string(), count);
    }

    let jobs = jobs::list_jobs(paths, jobs_limit, 0).unwrap_or_default();
    let rows = jobs
        .into_iter()
        .map(|j| BundleJobRow {
            id: j.id,
            item_id: j.item_id,
            batch_id: j.batch_id,
            job_type: j.job_type,
            status: job_status_as_str(&j.status).to_string(),
            progress: j.progress,
            error: j.error.map(|value| redact_free_text(&value)),
            created_at_ms: j.created_at_ms,
            started_at_ms: j.started_at_ms,
            finished_at_ms: j.finished_at_ms,
        })
        .collect();

    Ok((
        BundleDbInfo {
            schema_version,
            counts,
        },
        rows,
    ))
}

fn add_redacted_failed_job_logs<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    paths: &AppPaths,
    retention: &jobs::JobLogRetentionPolicy,
    recent_failed_jobs: &[BundleJobRow],
    options: zip::write::FileOptions,
) -> Result<()> {
    let job_rows = jobs::list_jobs(paths, 500, 0).unwrap_or_default();
    let mut failed_by_id: BTreeMap<String, jobs::JobRow> = BTreeMap::new();
    for job in job_rows {
        if !matches!(job.status, jobs::JobStatus::Failed) {
            continue;
        }
        failed_by_id.insert(job.id.clone(), job);
    }

    const MAX_LOG_BYTES_PER_FILE: u64 = 2 * 1024 * 1024;

    for row in recent_failed_jobs.iter().take(10) {
        let Some(job) = failed_by_id.get(&row.id) else {
            continue;
        };
        let base_path = PathBuf::from(&job.logs_path);
        let log_paths = log_path_candidates(&base_path, retention.max_backups);
        for path in log_paths {
            if !path.exists() || !path.is_file() {
                continue;
            }

            let file_name = match path.file_name().and_then(|v| v.to_str()) {
                Some(v) if !v.trim().is_empty() => v,
                _ => continue,
            };
            let zip_path = format!("logs/jobs/{file_name}");
            write_redacted_jsonl_file_to_zip(
                zip,
                &zip_path,
                &path,
                MAX_LOG_BYTES_PER_FILE,
                options,
            )?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::io::Read;

    #[test]
    fn export_bundle_redacts_secrets_in_logs_and_job_errors() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        db::ensure_schema(&paths).expect("schema");

        let job_id = "job_diagnostics_redaction_test";
        let log_path = paths.job_logs_dir().join(format!("{job_id}.jsonl"));
        std::fs::write(
            &log_path,
            concat!(
                "{\"event\":\"download\",\"auth_cookie\":\"verysecret\",\"authorization\":\"Bearer abcdef\",",
                "\"url\":\"https://example.com/private?id=123\",\"path\":\"C:\\\\Users\\\\Alice\\\\video.mp4\"}\n"
            ),
        )
        .expect("write log");

        let logs_path_str = log_path.to_string_lossy().to_string();
        let conn = db::open(&paths).expect("open db");
        db::migrate(&conn).expect("migrate");
        conn.execute(
            r#"
INSERT INTO job(
  id, item_id, batch_id, type, status, progress, error, params_json,
  created_at_ms, started_at_ms, finished_at_ms, logs_path
) VALUES (?1, NULL, NULL, ?2, ?3, 0.0, ?4, ?5, ?6, NULL, ?7, ?8)
"#,
            params![
                job_id,
                "download_direct_url",
                "failed",
                "authorization: Bearer abcdef cookie=verysecret url=https://example.com/private?id=123 path=C:\\Users\\Alice\\video.mp4",
                "{}",
                now_ms(),
                now_ms(),
                logs_path_str
            ],
        )
        .expect("insert job");

        let out_path = dir.path().join("diagnostics.zip");
        export_diagnostics_bundle(&paths, &out_path, "VoxVulgi", "0.0.0").expect("export");

        let file = std::fs::File::open(&out_path).expect("open zip");
        let mut archive = zip::ZipArchive::new(file).expect("zip archive");

        let mut manifest = String::new();
        archive
            .by_name("manifest.json")
            .expect("manifest.json")
            .read_to_string(&mut manifest)
            .expect("read manifest");

        let mut jobs_failed = String::new();
        archive
            .by_name("jobs_failed.json")
            .expect("jobs_failed.json")
            .read_to_string(&mut jobs_failed)
            .expect("read jobs_failed");

        let mut redacted_log = String::new();
        archive
            .by_name(&format!("logs/jobs/{job_id}.jsonl"))
            .expect("job log")
            .read_to_string(&mut redacted_log)
            .expect("read log");

        for content in [&manifest, &jobs_failed, &redacted_log] {
            assert!(!content.contains("verysecret"), "cookie should be redacted");
            assert!(
                !content.contains("abcdef"),
                "bearer token should be redacted"
            );
            assert!(
                !content.contains("private?id=123"),
                "URL path/query should be redacted"
            );
            assert!(
                !content.contains("C:\\\\Users\\\\Alice"),
                "absolute path should be redacted"
            );
        }

        assert!(
            redacted_log.contains("<redacted>") || redacted_log.contains("<redacted_path>"),
            "redacted log should include redaction markers"
        );
    }
}
