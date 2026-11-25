use crate::AppState;
use tauri::State;
use voxvulgi_engine::localization_workspace_query::{self, WorkspacePage};

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
pub(crate) async fn localization_workspace_query(
    state: State<'_, AppState>, offset: usize, limit: usize,
) -> Result<WorkspacePage, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        localization_workspace_query::query_page(&paths, offset, limit).map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}
