// WP-0353 command parity (jobs_write). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Commands that change which jobs can run require the queue workers and wake them afterwards,
// like `jobs_cancel` and `jobs_retry`. Commands that only remove terminal history do not.

fn jobs_write_required(
    value: Option<String>, alias: Option<String>, key: &str,
) -> Result<String, String> {
    value.or(alias).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
        .ok_or_else(|| format!("missing required key {key}"))
}

#[tauri::command]
async fn jobs_cancel_all(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
) -> Result<usize, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let updated = query_store(state, move |store| store.desktop_cancel_all_jobs(&paths)).await?;
    queue.workers.wake();
    Ok(updated)
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_delete_terminal(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    job_id: Option<String>, jobId: Option<String>,
) -> Result<bool, String> {
    let job_id = jobs_write_required(job_id, jobId, "jobId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_delete_terminal_job(&paths, &job_id)).await
}

#[tauri::command]
async fn jobs_delete_terminal_matching_search(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, query: String, limit: usize,
) -> Result<jobs::ClearTerminalJobsSearchSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_delete_terminal_jobs_matching_search(&paths, &query, limit)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_clear_failed_for_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>,
    options: Option<jobs::ClearFailedJobsForItemOptions>,
) -> Result<jobs::ClearFailedJobsForItemSummary, String> {
    let item_id = jobs_write_required(item_id, itemId, "itemId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_clear_failed_jobs_for_item(&paths, &item_id, options)
    }).await
}

#[tauri::command]
async fn jobs_cleanup_preview(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<jobs::JobCleanupPreview, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_preview_jobs_cleanup(&paths)).await
}

#[tauri::command]
async fn jobs_flush_cache(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    options: Option<jobs::JobCleanupOptions>,
) -> Result<jobs::JobCleanupSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_flush_jobs_cache(&paths, options)).await
}

#[tauri::command]
async fn jobs_purge_terminal_history(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    older_than_days: u32, include_succeeded: bool, dry_run: bool,
) -> Result<jobs::PurgeTerminalHistoryReceipt, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_purge_terminal_history");
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_purge_terminal_job_history(&paths, older_than_days, include_succeeded, dry_run)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_backfill_titles_for_batch(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, batch_id: Option<String>, batchId: Option<String>,
    limit: Option<usize>,
) -> Result<jobs::JobTitleBackfillSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_backfill_titles_for_batch");
    let batch_id = jobs_write_required(batch_id, batchId, "batchId")?;
    query_store(state, move |store| {
        store.desktop_backfill_job_titles_for_batch(&batch_id, limit.unwrap_or(500))
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_retry_batch_failed_dry_run(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, batch_id: Option<String>, batchId: Option<String>,
) -> Result<jobs::RetryBatchFailedSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_retry_batch_failed_dry_run");
    let batch_id = jobs_write_required(batch_id, batchId, "batchId")?;
    query_store(state, move |store| store.desktop_retry_failed_jobs_for_batch_dry_run(&batch_id)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_retry_batch_failed(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    batch_id: Option<String>, batchId: Option<String>,
) -> Result<jobs::RetryBatchFailedSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_retry_batch_failed");
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let batch_id = jobs_write_required(batch_id, batchId, "batchId")?;
    let paths = paths.inner().clone();
    let result = query_store(state, move |store| {
        store.desktop_retry_failed_jobs_for_batch(&paths, &batch_id)
    }).await;
    // Wake even after an error: targets retried before it are already queued.
    queue.workers.wake();
    result
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_repair_batch(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    batch_id: Option<String>, batchId: Option<String>,
) -> Result<jobs::RetryBatchFailedSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_repair_batch");
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let batch_id = jobs_write_required(batch_id, batchId, "batchId")?;
    let paths = paths.inner().clone();
    let result = query_store(state, move |store| store.desktop_repair_batch(&paths, &batch_id)).await;
    queue.workers.wake();
    result
}

/// Starts a batch dry run, retry or repair in the background. The receipt lives in the same
/// in-memory registry `jobs_batch_operation_get` reads.
#[tauri::command]
#[allow(non_snake_case)]
fn jobs_batch_operation_start(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    mode: String, batch_id: Option<String>, batchId: Option<String>,
) -> Result<super::JobsBatchOperationSnapshot, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_batch_operation_start");
    let mode = mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "dry_run" | "retry" | "repair") {
        return Err("mode must be dry_run, retry, or repair".to_string());
    }
    let batch_query = jobs_write_required(batch_id, batchId, "batchId")?;
    let queues_jobs = mode != "dry_run";
    if queues_jobs && app.try_state::<DesktopQueue>().is_none() {
        return Err("Queue workers are disabled in safe mode".to_string());
    }
    let started_at_ms = super::now_epoch_ms_i64();
    let request_id = {
        let mut operations = super::jobs_batch_operations().lock()
            .map_err(|_| "batch operation registry is unavailable".to_string())?;
        super::prune_jobs_batch_operations(&mut operations, started_at_ms);
        if let Some(existing) = operations.values().find(|operation| {
            operation.state == "running" && operation.mode == mode && operation.batch_query == batch_query
        }) {
            return Ok(existing.clone());
        }
        if operations.len() >= 128 {
            return Err("too many batch operations are still running; wait for one to finish".to_string());
        }
        let sequence = super::JOBS_BATCH_OPERATION_SEQUENCE
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let request_id = format!("jobs-batch-{started_at_ms}-{sequence}");
        operations.insert(request_id.clone(), super::JobsBatchOperationSnapshot {
            request_id: request_id.clone(),
            mode: mode.clone(),
            batch_query: batch_query.clone(),
            state: "running".to_string(),
            started_at_ms,
            finished_at_ms: None,
            summary: None,
            error: None,
        });
        request_id
    };

    let store = Arc::clone(&state);
    let paths = paths.inner().clone();
    super::append_diagnostics_trace_row_best_effort(
        &paths,
        "jobs_batch_operation_started",
        serde_json::json!({"request_id": request_id, "mode": mode, "batch_query": batch_query}),
        "info",
    );
    let operation_request_id = request_id.clone();
    tauri::async_runtime::spawn(async move {
        let worker_paths = paths.clone();
        let worker_mode = mode.clone();
        let worker_batch_query = batch_query.clone();
        let result = tauri::async_runtime::spawn_blocking(move || match worker_mode.as_str() {
            "dry_run" => store.desktop_retry_failed_jobs_for_batch_dry_run(&worker_batch_query),
            "retry" => store.desktop_retry_failed_jobs_for_batch(&worker_paths, &worker_batch_query),
            _ => store.desktop_repair_batch(&worker_paths, &worker_batch_query),
        }).await.map_err(|error| format!("batch operation worker failed: {error}")).and_then(|result| result);
        if queues_jobs {
            if let Some(queue) = app.try_state::<DesktopQueue>() { queue.workers.wake(); }
        }
        let finished_at_ms = super::now_epoch_ms_i64();
        let (event, level, trace_error) = match &result {
            Ok(_) => ("jobs_batch_operation_completed", "info", None),
            Err(error) => ("jobs_batch_operation_failed", "error", Some(error.clone())),
        };
        if let Ok(mut operations) = super::jobs_batch_operations().lock() {
            if let Some(operation) = operations.get_mut(&operation_request_id) {
                operation.state = (if result.is_ok() { "succeeded" } else { "failed" }).to_string();
                operation.finished_at_ms = Some(finished_at_ms);
                match result {
                    Ok(summary) => operation.summary = Some(summary),
                    Err(error) => operation.error = Some(error),
                }
            }
        }
        super::append_diagnostics_trace_row_best_effort(
            &paths,
            event,
            serde_json::json!({
                "request_id": operation_request_id,
                "mode": mode,
                "batch_query": batch_query,
                "started_at_ms": started_at_ms,
                "finished_at_ms": finished_at_ms,
                "elapsed_ms": finished_at_ms.saturating_sub(started_at_ms),
                "error": trace_error,
            }),
            level,
        );
    });

    super::jobs_batch_operations().lock()
        .map_err(|_| "batch operation registry is unavailable".to_string())?
        .get(&request_id).cloned()
        .ok_or_else(|| "batch operation receipt disappeared".to_string())
}

/// Returns an exact set of `running` rows to the queue after a crash. SurrealDB startups that run
/// the queue recover such rows themselves, so this is refused while any process owns the queue:
/// its running rows belong to live workers.
#[tauri::command]
async fn jobs_recover_orphaned_running(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    expected_job_ids: Vec<String>, confirmation: String,
) -> Result<jobs::OrphanedRunningJobRecoveryReceipt, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_recover_orphaned_running");
    use sha2::{Digest, Sha256};

    let headless = super::agent_bridge_state().lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner).agent_headless;
    if !headless {
        return Err("orphaned running-job recovery requires --agent-headless".to_string());
    }
    let mut normalized_ids = expected_job_ids.iter().map(|value| value.trim().to_string()).collect::<Vec<_>>();
    if normalized_ids.is_empty() || normalized_ids.iter().any(|value| value.is_empty()) {
        return Err("orphaned running-job recovery requires a non-empty exact job-id set".to_string());
    }
    normalized_ids.sort();
    let input_count = normalized_ids.len();
    normalized_ids.dedup();
    if normalized_ids.len() != input_count {
        return Err("orphaned running-job recovery refuses duplicate job IDs".to_string());
    }
    let mut hasher = Sha256::new();
    for id in &normalized_ids {
        hasher.update(id.as_bytes());
        hasher.update([0]);
    }
    let expected_confirmation = format!("RECOVER_ORPHANED_RUNNING:{:x}", hasher.finalize());
    if confirmation.trim() != expected_confirmation {
        return Err(format!("orphaned running-job recovery requires confirmation {expected_confirmation}"));
    }
    if app.try_state::<DesktopQueue>().is_some() {
        return Err("orphaned running-job recovery is refused while this app runs the queue: its running jobs belong to live workers, and interrupted jobs were already recovered at startup".to_string());
    }
    let ownership = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
        .open(paths.base_dir.join("surreal_desktop_queue.lock"))
        .map_err(|error| format!("SurrealDB queue ownership unavailable: {error}"))?;
    ownership.try_lock().map_err(|error| {
        format!("orphaned running-job recovery is refused while another process runs the queue: {error}")
    })?;
    let receipt = query_store(state, move |store| {
        let _ownership = ownership;
        store.desktop_recover_orphaned_running_jobs_exact(&normalized_ids)
    }).await?;
    super::append_diagnostics_trace_row_best_effort(
        &paths,
        "jobs_orphaned_running_recovered",
        serde_json::json!({
            "recovered_count": receipt.rows.len(),
            "recovered_job_ids": receipt.rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>(),
            "queue_paused": receipt.queue_paused,
        }),
        "warn",
    );
    Ok(receipt)
}
