use crate::{AppState, InvokeTimer};
use tauri::State;
use voxvulgi_engine::library;

// These projections can scan large parts of the library. Admit one at a time
// before taking a database reader so queue operations retain reader capacity.
pub(crate) static LIBRARY_PROJECTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
pub async fn library_query_rows(
    state: State<'_, AppState>,
    item_ids: Vec<String>,
    search_query: Option<String>,
) -> Result<Vec<library::HydratedLibraryItem>, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_query_rows");
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::query_items_by_ids_with_search(&paths, &item_ids, search_query.as_deref())
            .map_err(|error| error.to_string())
    })
        .await.map_err(|error| error.to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
pub async fn library_collection_snapshot(state: State<'_, AppState>, options: library::LibraryQueryOptions, include_grouping: bool) -> Result<library::LibraryCollectionSnapshot, String> {
    let _timer = InvokeTimer::start(state.paths.clone(), "library_collection_snapshot");
    let paths = state.paths.clone();
    let permit = LIBRARY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        library::query_collection_snapshot(&paths, &options, include_grouping).map_err(|error| error.to_string())
    })
        .await.map_err(|error| error.to_string())?
}
