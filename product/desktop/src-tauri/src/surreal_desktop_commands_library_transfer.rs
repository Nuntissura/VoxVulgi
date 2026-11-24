// WP-0353 command parity (library_transfer). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Library-bundle import and library-metadata transfer write in bounded, checkpointed chunks with
// an exported, hashed pre-image under `config/library_transfer_runs/<run id>/`; repeating the same
// action resumes an interrupted run. Neither moves, copies or deletes a media file. The fallback
// resync copies, verifies and relinks before it deletes a fallback copy, like the original.

#[tauri::command]
async fn video_library_bundle_import(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, in_path: String,
) -> Result<voxvulgi_engine::video_libraries::VideoLibraryBundleSummary, String> {
    let paths = paths.inner().clone();
    let _timer = super::InvokeTimer::start(paths.clone(), "video_library_bundle_import");
    query_store(state, move |store| store.desktop_import_video_library_bundle(&paths, Path::new(&in_path))).await
}

#[tauri::command]
async fn video_library_metadata_transfer(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    request: voxvulgi_engine::video_libraries::VideoLibraryMetadataTransferRequest,
) -> Result<voxvulgi_engine::video_libraries::VideoLibraryMetadataTransferSummary, String> {
    let paths = paths.inner().clone();
    let _timer = super::InvokeTimer::start(paths.clone(), "video_library_metadata_transfer");
    query_store(state, move |store| store.desktop_transfer_video_library_metadata(&paths, request)).await
}

#[tauri::command]
async fn library_resync_local_fallback(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<library::FallbackResyncReport, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_resync_local_fallback_downloads(&paths)).await
}

/// Not a SQLite command and not called by the frontend: restores what one import or metadata
/// transfer run wrote (see `desktop_library_transfer_undo`). Registration is optional.
#[tauri::command]
async fn library_transfer_undo_run(
    state: State<'_, Arc<SurrealTrial>>, run_id: String,
) -> Result<voxvulgi_engine::surreal_parity_library_transfer::LibraryTransferUndoReport, String> {
    query_store(state, move |store| store.desktop_library_transfer_undo(&run_id)).await
}
