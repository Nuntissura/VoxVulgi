// WP-0353 command parity (media_cleanup). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Ported: every Media cleanup stage. The stages that move media or relink library items
// (`media_cleanup_reconciliation_apply`, `media_cleanup_apply`, `media_cleanup_rollback`) keep the
// original's journal and filesystem order; see `surreal_parity_media_cleanup.rs`.

#[tauri::command]
async fn media_cleanup_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<Option<voxvulgi_engine::media_cleanup::MediaCleanupRun>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_get");
    query_store(state, move |store| store.desktop_media_cleanup_get(&run_id)).await
}

#[tauri::command]
async fn media_cleanup_latest(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<Option<voxvulgi_engine::media_cleanup::MediaCleanupRun>, String> {
    query_store(state, SurrealTrial::desktop_media_cleanup_latest).await
}

#[tauri::command]
async fn media_cleanup_create(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    roots: Vec<String>, quarantine_root: Option<String>,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupRun, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_create");
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_media_cleanup_create(&paths, roots, quarantine_root)).await
}

#[tauri::command]
async fn media_cleanup_inventory_advance(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    run_id: String, max_files: Option<usize>,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupAdvanceSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_inventory_advance");
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_media_cleanup_inventory_advance(&paths, &run_id, max_files)
    }).await
}

#[tauri::command]
async fn media_cleanup_hash_advance(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    run_id: String, max_files: Option<usize>,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupAdvanceSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_hash_advance");
    query_store(state, move |store| store.desktop_media_cleanup_hash_advance(&run_id, max_files)).await
}

#[tauri::command]
async fn media_cleanup_reconciliation_preview(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupReconciliationSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_reconciliation_preview");
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_media_cleanup_reconciliation_preview(&paths, &run_id)
    }).await
}

#[tauri::command]
async fn media_cleanup_reconciliation_apply(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupReconciliationSummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_reconciliation_apply");
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_media_cleanup_reconciliation_apply(&paths, &run_id)
    }).await
}

#[tauri::command]
async fn media_cleanup_apply(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupApplySummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_apply");
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_media_cleanup_apply(&paths, &run_id)).await
}

#[tauri::command]
async fn media_cleanup_rollback(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupApplySummary, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_rollback");
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_media_cleanup_rollback(&paths, &run_id)).await
}

#[tauri::command]
async fn media_cleanup_groups(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<Vec<voxvulgi_engine::media_cleanup::MediaCleanupGroup>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_groups");
    query_store(state, move |store| store.desktop_media_cleanup_groups(&run_id)).await
}

#[tauri::command]
async fn media_cleanup_variants(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, run_id: String,
) -> Result<Vec<voxvulgi_engine::media_cleanup::MediaCleanupVariant>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_variants");
    query_store(state, move |store| store.desktop_media_cleanup_variants(&run_id)).await
}

#[tauri::command]
async fn media_cleanup_group_decide(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    run_id: String, group_id: String, decision: String, keeper_path: Option<String>,
) -> Result<voxvulgi_engine::media_cleanup::MediaCleanupGroup, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "media_cleanup_group_decide");
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_media_cleanup_group_decide(&paths, &run_id, &group_id, &decision, keeper_path.as_deref())
    }).await
}
