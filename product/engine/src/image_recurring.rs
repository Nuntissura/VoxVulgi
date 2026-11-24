use super::*;

pub fn enqueue_image_subscription_refresh(
    paths: &AppPaths,
    id: &str,
    manual: bool,
) -> Result<Option<JobRow>> {
    let mut conn = db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = crate::image_subscriptions::image_subscription_by_id_conn(&tx, id)?
        .ok_or_else(|| EngineError::InstallFailed(format!("Image subscription not found: {id}")))?;
    if !row.active {
        return if manual {
            Err(EngineError::InstallFailed("Image subscription is archived; enable it before checking".into()))
        } else { Ok(None) };
    }
    if matches!(row.last_job_status.as_deref(), Some("queued" | "running")) {
        let existing = row.last_job_id.clone();
        tx.commit()?;
        drop(conn);
        return existing.map(|id| get_job(paths, &id)).transpose().map(Option::flatten);
    }
    let now = now_ms();
    if !manual && (is_queue_paused_conn(&tx)?
        || row.next_allowed_refresh_at_ms.is_some_and(|next| next > now)
        || row.last_queued_at_ms.is_some_and(|last| last > now.saturating_sub(row.refresh_interval_minutes.saturating_mul(60_000)))) {
        return Ok(None);
    }
    let prefix = match row.source_kind {
        crate::image_subscriptions::ImageSubscriptionSourceKind::Web => "image_subscription",
        crate::image_subscriptions::ImageSubscriptionSourceKind::Pinterest => "pinterest_subscription",
    };
    let params_json = serde_json::to_string(&DownloadImageBatchParams {
        start_urls: vec![row.source_url],
        max_pages: row.max_pages,
        delay_ms: row.delay_ms,
        allow_cross_domain: row.allow_cross_domain,
        follow_content_links: row.follow_content_links,
        skip_url_keywords: row.skip_url_keywords,
        output_subdir: format!("{prefix}_{}", row.id),
        output_dir: row.output_dir_override,
        auth_cookie: None,
        source_subscription_id: Some(row.id.clone()),
    })?;
    let mut job = enqueue_with_type_item_batch_track_and_id_conn(
        &tx, paths, JobType::DownloadImageBatch, params_json, None,
        Some(Uuid::new_v4().to_string()), JobTrack::ImageArchive,
        Uuid::new_v4().to_string(),
    )?;
    tx.execute("UPDATE job SET target_title=?1 WHERE id=?2", params![row.title, job.id])?;
    job.target_title = Some(row.title);
    tx.execute(
        "UPDATE image_subscription SET last_job_id=?1,last_queued_at_ms=?2,updated_at_ms=?2 WHERE id=?3",
        params![job.id, now, row.id],
    )?;
    tx.commit()?;
    Ok(Some(job))
}

pub(super) fn tick(paths: &AppPaths) {
    if job_runner_shutdown_requested() || JOB_RUNNER_SAFE_MODE.load(Ordering::SeqCst) {
        return;
    }
    if !crate::config::subscription_auto_sync_enabled(paths) { return; }
    let providers: [(&str, fn(&AppPaths) -> Result<Vec<JobRow>>); 4] = [
        ("youtube", subscriptions::queue_all_active_youtube_subscriptions),
        ("instagram", crate::instagram_subscriptions::queue_all_active_instagram_subscriptions),
        ("tiktok", crate::tiktok_subscriptions::queue_all_active_tiktok_subscriptions),
        ("images", crate::image_subscriptions::queue_due_image_subscriptions),
    ];
    for (provider, queue_due) in providers {
        if job_runner_shutdown_requested() { return; }
        match queue_due(paths) {
            Ok(rows) if !rows.is_empty() => append_engine_diagnostics_trace_row_best_effort(
                paths, "subscription_schedule_tick", "info", serde_json::json!({"provider":provider,"queued":rows.len()})),
            Err(error) => append_engine_diagnostics_trace_row_best_effort(
                paths, "subscription_schedule_error", "warn", serde_json::json!({"provider":provider,"error":error.to_string()})),
            _ => {}
        }
    }
}

pub(super) fn record_terminal_conn(
    conn: &rusqlite::Connection,
    job_id: &str,
    error: Option<&str>,
) -> Result<()> {
    let now = now_ms();
    match error {
        Some(error) => {
            let error = redact_auth_credential_locators(error).chars().take(2_000).collect::<String>();
            conn.execute("UPDATE image_subscription SET last_error_at_ms=?1,last_error=?2,consecutive_failures=consecutive_failures+1,next_allowed_refresh_at_ms=?1+refresh_interval_minutes*60000,updated_at_ms=?1 WHERE last_job_id=?3", params![now,error,job_id])?;
        }
        None => {
            conn.execute("UPDATE image_subscription SET last_success_at_ms=?1,last_error_at_ms=NULL,last_error=NULL,consecutive_failures=0,next_allowed_refresh_at_ms=?1+refresh_interval_minutes*60000,updated_at_ms=?1 WHERE last_job_id=?2", params![now,job_id])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0341_image_refresh_admission_reuses_one_canonical_pending_job() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let row = crate::image_subscriptions::upsert_image_subscription(&paths, crate::image_subscriptions::ImageSubscriptionUpsert {
            id: None, title: "Gallery".into(), source_url: "https://example.com/gallery".into(),
            source_kind: Default::default(), output_dir_override: None, active: true,
            refresh_interval_minutes: Some(60), max_pages: Some(50), delay_ms: Some(350),
            allow_cross_domain: Some(false), follow_content_links: Some(true), skip_url_keywords: vec![],
        }).unwrap();
        let first = enqueue_image_subscription_refresh(&paths, &row.id, true).unwrap().unwrap();
        let second = enqueue_image_subscription_refresh(&paths, &row.id, true).unwrap().unwrap();
        assert_eq!(first.id, second.id);
        assert_eq!(get_job(&paths, &first.id).unwrap().unwrap().track, "image_archive");
        let stored = crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap();
        assert_eq!(stored.last_job_id.as_deref(), Some(first.id.as_str()));
        assert!(stored.last_queued_at_ms.is_some());
        let parameters: serde_json::Value = serde_json::from_str(&first.params_json).unwrap();
        assert_eq!(parameters["source_subscription_id"], row.id);
        crate::image_subscriptions::archive_image_subscription(&paths, &row.id).unwrap();
        assert!(enqueue_image_subscription_refresh(&paths, &row.id, true).is_err());
    }
    fn image_terminal_fixture() -> (tempfile::TempDir, AppPaths, crate::image_subscriptions::ImageSubscriptionRow) {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let row = crate::image_subscriptions::upsert_image_subscription(&paths, crate::image_subscriptions::ImageSubscriptionUpsert {
            id: None, title: "Gallery".into(), source_url: "https://example.com/gallery".into(), source_kind: Default::default(),
            output_dir_override: None, active: true, refresh_interval_minutes: Some(60), max_pages: Some(50), delay_ms: Some(350),
            allow_cross_domain: Some(false), follow_content_links: Some(true), skip_url_keywords: vec![],
        }).unwrap();
        (directory, paths, row)
    }

    fn start_image_fixture_job(paths: &AppPaths, job_id: &str) {
        let conn = db::write_context(paths).unwrap();
        assert_eq!(conn.execute("UPDATE job SET status='running' WHERE id=?1 AND status='queued'", [job_id]).unwrap(), 1);
    }

    #[test]
    fn wp0341_image_terminal_status_and_source_receipt_commit_together() {
        let (_directory, paths, row) = image_terminal_fixture();
        let first = enqueue_image_subscription_refresh(&paths, &row.id, true).unwrap().unwrap();
        set_succeeded(&paths, &first.id).unwrap();
        assert_eq!(get_job(&paths, &first.id).unwrap().unwrap().status, JobStatus::Queued);
        assert!(crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap().last_success_at_ms.is_none());
        start_image_fixture_job(&paths, &first.id);
        assert!(crate::image_subscriptions::record_image_subscription_started(&paths, &row.id, &first.id).unwrap());
        set_succeeded(&paths, &first.id).unwrap();
        let succeeded = crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap();
        assert_eq!(succeeded.last_job_status.as_deref(), Some("succeeded"));
        assert!(succeeded.last_success_at_ms.is_some());
        assert_eq!(succeeded.consecutive_failures, 0);
        let failed = enqueue_image_subscription_refresh(&paths, &row.id, true).unwrap().unwrap();
        start_image_fixture_job(&paths, &failed.id);
        set_failed(&paths, &failed.id, "Source unavailable").unwrap();
        let stored = crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap();
        assert_eq!(stored.last_job_status.as_deref(), Some("failed"));
        assert_eq!(stored.last_error.as_deref(), Some("Source unavailable"));
        assert_eq!(stored.consecutive_failures, 1);
        set_failed(&paths, &failed.id, "duplicate terminal publication").unwrap();
        assert_eq!(crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap().consecutive_failures, 1);
    }

    #[test]
    fn wp0341_image_old_terminal_cannot_publish_success_for_an_edited_source() {
        let (_directory, paths, row) = image_terminal_fixture();
        let old = enqueue_image_subscription_refresh(&paths, &row.id, true).unwrap().unwrap();
        start_image_fixture_job(&paths, &old.id);
        crate::image_subscriptions::upsert_image_subscription(&paths, crate::image_subscriptions::ImageSubscriptionUpsert {
            id: Some(row.id.clone()), title: "New source".into(), source_url: "https://example.com/new-gallery".into(), source_kind: Default::default(),
            output_dir_override: None, active: true, refresh_interval_minutes: Some(60), max_pages: Some(50), delay_ms: Some(350),
            allow_cross_domain: Some(false), follow_content_links: Some(true), skip_url_keywords: vec![],
        }).unwrap();
        set_succeeded(&paths, &old.id).unwrap();
        assert_eq!(get_job(&paths, &old.id).unwrap().unwrap().status, JobStatus::Succeeded);
        let changed = crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap();
        assert_eq!(changed.source_url, "https://example.com/new-gallery");
        assert!(changed.last_job_id.is_none());
        assert!(changed.last_success_at_ms.is_none());
    }

    #[test]
    fn wp0341_image_terminal_source_write_failure_rolls_back_job_success() {
        let (_directory, paths, row) = image_terminal_fixture();
        let job = enqueue_image_subscription_refresh(&paths, &row.id, true).unwrap().unwrap();
        start_image_fixture_job(&paths, &job.id);
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute_batch("CREATE TRIGGER image_receipt_abort BEFORE UPDATE OF last_success_at_ms ON image_subscription BEGIN SELECT RAISE(ABORT,'injected source receipt failure'); END").unwrap();
        }
        assert!(set_succeeded(&paths, &job.id).is_err());
        assert_eq!(get_job(&paths, &job.id).unwrap().unwrap().status, JobStatus::Running);
        assert!(crate::image_subscriptions::image_subscription_by_id(&paths, &row.id).unwrap().unwrap().last_success_at_ms.is_none());
    }

}
