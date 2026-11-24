// WP-0353 command parity (jobs_read). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Read-only job views plus the three job settings stored in `meta`. Nothing here changes which
// jobs can run, so no command needs the queue workers.

// Group lists and the subscription media panel poll `jobs_search_page`; each call is one pass
// over the job index, so overlapping polls wait here instead of stacking scans on the store.
static JOBS_READ_SEARCH: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn jobs_read_required(
    value: Option<String>, alias: Option<String>, key: &str,
) -> Result<String, String> {
    value.or(alias).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
        .ok_or_else(|| format!("missing required key {key}"))
}

/// Output status for many items: the `item_outputs` projection, 40 items per store read.
fn jobs_read_item_outputs(
    store: &SurrealTrial, paths: &AppPaths, item_ids: &[String],
) -> Result<Vec<super::ItemOutputs>, String> {
    let mut outputs = Vec::with_capacity(item_ids.len());
    for chunk in item_ids.chunks(40) {
        outputs.extend(copied_localization_outputs(store, paths, chunk)?);
    }
    Ok(outputs)
}

#[tauri::command]
async fn jobs_search_page(
    state: State<'_, Arc<SurrealTrial>>, query: String, limit: usize, offset: usize,
    track: Option<String>, subscription_id: Option<String>, status: Option<String>,
    group_key: Option<String>, extra_filter: Option<String>,
) -> Result<jobs::JobSearchPage, String> {
    let permit = JOBS_READ_SEARCH.acquire().await.map_err(|error| error.to_string())?;
    query_store(state, move |store| {
        let _permit = permit;
        store.desktop_jobs_search_page(
            &query, limit, offset, track.as_deref(), subscription_id.as_deref(), status.as_deref(),
            group_key.as_deref(), extra_filter.as_deref(),
        )
    }).await
}

#[tauri::command]
async fn jobs_search(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    query: String, limit: usize, track: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_search");
    let permit = JOBS_READ_SEARCH.acquire().await.map_err(|error| error.to_string())?;
    query_store(state, move |store| {
        let _permit = permit;
        store.desktop_jobs_search(&query, limit, track.as_deref())
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_list_for_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, limit: usize, offset: usize,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_list_for_item");
    let item_id = jobs_read_required(item_id, itemId, "itemId")?;
    query_store(state, move |store| store.desktop_jobs_for_item(&item_id, limit, offset)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_batch_detail(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    batch_id: Option<String>, batchId: Option<String>,
) -> Result<jobs::JobBatchDetail, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_batch_detail");
    let batch_id = jobs_read_required(batch_id, batchId, "batchId")?;
    query_store(state, move |store| store.desktop_job_batch_detail(&batch_id)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_export_unresolved_batch(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    batch_id: Option<String>, batchId: Option<String>, format: Option<String>,
) -> Result<jobs::JobExportPayload, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_export_unresolved_batch");
    let batch_id = jobs_read_required(batch_id, batchId, "batchId")?;
    let format = format.unwrap_or_else(|| "csv".to_string());
    query_store(state, move |store| {
        store.desktop_export_unresolved_jobs_for_batch(&batch_id, &format)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_outputs_many(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_ids: Option<Vec<String>>, itemIds: Option<Vec<String>>,
) -> Result<Vec<super::ItemOutputs>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "item_outputs_many");
    let ids = library_ids(item_ids.or(itemIds).unwrap_or_default());
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let paths = paths.inner().clone();
    query_store(state, move |store| jobs_read_item_outputs(store, &paths, &ids)).await
}

#[tauri::command]
async fn jobs_subscription_index_status(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    job_id: Option<String>, subscription_id: Option<String>,
) -> Result<Option<jobs::SubscriptionIndexReceipt>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| match job_id {
        Some(id) => store.desktop_subscription_index_status(&paths, &id),
        None => store.desktop_latest_subscription_index_status(
            &paths, subscription_id.as_deref().ok_or("subscription_id is required without job_id")?,
        ),
    }).await
}

#[tauri::command]
async fn jobs_runtime_settings_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<jobs::JobRuntimeSettings, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_runtime_settings_get");
    query_store(state, SurrealTrial::desktop_job_runtime_settings).await
}

/// Stored only: as in the SQLite build, the queue workers dispatch by the per-track budgets
/// (`jobs_track_runtime_set`), not by this global value.
#[tauri::command]
async fn jobs_runtime_settings_set(
    state: State<'_, Arc<SurrealTrial>>, max_concurrency: usize,
) -> Result<jobs::JobRuntimeSettings, String> {
    query_store(state, move |store| store.desktop_set_job_runtime_max_concurrency(max_concurrency)).await
}

#[tauri::command]
async fn jobs_terminal_retention_get(state: State<'_, Arc<SurrealTrial>>) -> Result<u32, String> {
    query_store(state, SurrealTrial::desktop_terminal_job_retention_days).await
}

#[tauri::command]
async fn jobs_terminal_retention_set(
    state: State<'_, Arc<SurrealTrial>>, days: u32,
) -> Result<u32, String> {
    query_store(state, move |store| store.desktop_set_terminal_job_retention_days(days)).await
}

/// Stores the track budgets and returns the same snapshot `jobs_track_runtime_get` reads.
#[tauri::command]
async fn jobs_track_runtime_set(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    settings: jobs::JobTrackRuntimeSettings,
) -> Result<jobs::JobTracksRuntimeSnapshot, String> {
    let (providers, fixtures) = app.try_state::<DesktopQueue>().map_or((false, false), |queue| {
        (queue.workers.providers_enabled(), queue.workers.direct_video_enabled())
    });
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_set_job_track_runtime_settings(&paths, settings)?;
        store.desktop_jobs_track_runtime(&paths, providers, fixtures)
    }).await
}
