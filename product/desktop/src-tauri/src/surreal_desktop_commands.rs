// WP-0353: SurrealDB-native replacements for shared desktop commands whose SQLite
// implementation cannot run once the profile lives in SurrealDB.
//
// This file is `include!`d into `surreal_desktop_mode.rs`: Tauri exports the command macro of
// any non-private function at the crate root, where it would collide with the SQLite command
// of the same name, so replacements must be private functions of the module that registers them.

/// Persists safe mode for the next launch and holds the queue now. Leaving safe mode never
/// resumes the queue: the operator resumes it explicitly, and workers start on the next launch.
#[tauri::command]
async fn safe_mode_set(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    shared: State<'_, super::AppState>, enabled: bool,
) -> Result<super::SafeModeStatus, String> {
    use std::sync::atomic::Ordering;

    config::save_safe_mode_config(&paths, &config::SafeModeConfig { enabled })
        .map_err(|error| error.to_string())?;
    let queue = app.try_state::<DesktopQueue>();
    if enabled && queue.is_some() {
        query_store(state.clone(), |store| store.desktop_set_queue_paused(true)).await?;
        if let Some(queue) = &queue { queue.workers.wake(); }
    }
    shared.safe_mode_enabled.store(enabled || queue.is_none(), Ordering::SeqCst);
    let queue_paused = queue.is_none()
        || query_store(state, SurrealTrial::desktop_queue_control).await?.paused;
    Ok(super::SafeModeStatus {
        enabled: shared.safe_mode_enabled.load(Ordering::SeqCst),
        persisted_enabled: enabled,
        cli_enabled: shared.safe_mode_cli,
        queue_paused,
    })
}
