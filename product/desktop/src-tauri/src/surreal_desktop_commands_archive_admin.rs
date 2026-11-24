// WP-0353 command parity (archive_admin). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Library and archive administration over the SurrealDB store. None of these commands moves,
// copies or deletes a media file.

#[tauri::command]
async fn library_canonical_media_relocate(
    state: State<'_, Arc<SurrealTrial>>, item_id: String, new_path: String,
) -> Result<library::LibraryItem, String> {
    query_store(state, move |store| store.desktop_relocate_canonical_media(&item_id, Path::new(&new_path))).await
}

#[tauri::command]
async fn library_canonical_source_replace(
    state: State<'_, Arc<SurrealTrial>>, service: String, media_id: String, new_url: String,
) -> Result<(), String> {
    query_store(state, move |store| store.desktop_replace_canonical_source_url(&service, &media_id, &new_url)).await
}

#[tauri::command]
async fn library_canonical_record_remove(
    state: State<'_, Arc<SurrealTrial>>, item_id: String,
) -> Result<bool, String> {
    query_store(state, move |store| store.desktop_remove_canonical_library_record(&item_id)).await
}

#[tauri::command]
async fn youtube_subscriptions_import_existing_downloads(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    scan_dir: String, max_depth: Option<usize>, max_files: Option<usize>,
) -> Result<subscriptions::ExistingDownloadsImportSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_import_existing_downloads_index_only(&paths, Path::new(&scan_dir), max_depth, max_files)
    }).await
}

#[tauri::command]
async fn video_library_bundle_export(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, out_path: String,
) -> Result<voxvulgi_engine::video_libraries::VideoLibraryBundleSummary, String> {
    let paths = paths.inner().clone();
    let _timer = super::InvokeTimer::start(paths.clone(), "video_library_bundle_export");
    query_store(state, move |store| store.desktop_export_video_library_bundle(&paths, Path::new(&out_path))).await
}

// Round 2 (archive_subscriptions). The 4KVDP export folder and app-state database are only read.

/// Seeded video IDs become archive members, which the SurrealDB refresh never downloads again.
#[tauri::command]
async fn youtube_subscriptions_seed_archive_scan(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, scan_dir: String, subscription_id: Option<String>,
) -> Result<subscriptions::YoutubeSubscriptionArchiveSeedSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_seed_archive_from_scan(&paths, Path::new(&scan_dir), subscription_id)
    }).await
}

#[tauri::command]
async fn youtube_subscriptions_import_4kvdp_dir(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, dir_path: String,
) -> Result<subscriptions::YoutubeSubscriptionsImport4kvdpSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_import_youtube_subscriptions_4kvdp_dir(&paths, Path::new(&dir_path))).await
}

#[tauri::command]
async fn youtube_subscriptions_import_4kvdp_state(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, root_path: String, sqlite_path: Option<String>,
) -> Result<subscriptions::YoutubeSubscriptionsImport4kvdpStateSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        let sqlite_path = sqlite_path.map(PathBuf::from).filter(|path| !path.as_os_str().is_empty());
        store.desktop_import_youtube_subscriptions_4kvdp_state(&paths, Path::new(&root_path), sqlite_path.as_deref())
    }).await
}

#[tauri::command]
async fn youtube_imported_identity_enrich_4kvdp(
    state: State<'_, Arc<SurrealTrial>>, sqlite_path: Option<String>, dry_run: Option<bool>, max_items: Option<usize>,
) -> Result<subscriptions::YoutubeImportedIdentityEnrichmentSummary, String> {
    query_store(state, move |store| {
        let sqlite_path = sqlite_path.map(PathBuf::from).filter(|path| !path.as_os_str().is_empty());
        store.desktop_enrich_imported_youtube_identity_4kvdp(sqlite_path.as_deref(), dry_run.unwrap_or(true), max_items)
    }).await
}

#[tauri::command]
async fn youtube_queue_identity_reconcile(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    dry_run: Option<bool>, after_job_id: Option<String>, limit: Option<usize>,
) -> Result<jobs::YoutubeQueueIdentityReconcileSummary, String> {
    let paths = paths.inner().clone();
    let dry_run = dry_run.unwrap_or(true);
    let summary = query_store(state, move |store| {
        store.desktop_youtube_queue_identity_reconcile(&paths, dry_run, after_job_id.as_deref(), limit)
    }).await?;
    if !dry_run {
        if let Some(queue) = app.try_state::<DesktopQueue>() {
            queue.workers.wake();
        }
    }
    Ok(summary)
}

#[tauri::command]
async fn subscription_projections_rebuild(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<serde_json::Value, String> {
    let paths = paths.inner().clone();
    let _timer = super::InvokeTimer::start(paths.clone(), "subscription_projections_rebuild");
    query_store(state, move |store| store.desktop_rebuild_subscription_projections(&paths)).await
}

/// Run one bounded legacy-provenance backfill step. Callers can repeat while `has_more` is true.
#[tauri::command]
async fn library_download_lineage_backfill_step(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, limit: Option<usize>,
) -> Result<library::DownloadLineageBackfillState, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_download_lineage_backfill_step");
    query_store(state, move |store| store.desktop_backfill_download_lineage_batch(limit.unwrap_or(200))).await
}
