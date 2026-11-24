// WP-0353 command parity (job_types). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Each command queues the same job kind as its SQLite original; the SurrealDB localization
// worker lane runs it (`voxvulgi_engine::surreal_parity_job_types`).

/// The SQLite private-installer admission (`agent_control::admit_original_phase2_install`)
/// needs the install-proof owner, which the SurrealDB desktop never has.
fn job_types_headless_installer_refusal(app_state: &super::AppState) -> Result<(), String> {
    if !super::agent_bridge_state().lock().map_err(|_| "Agent bridge state is unavailable")?.agent_headless {
        return Ok(());
    }
    if app_state.safe_mode_enabled.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("Safe Mode blocks private installer actions".into());
    }
    Err("Explicit private installer owner required".into())
}

fn job_types_required(value: Option<String>, alias: Option<String>, key: &str) -> Result<String, String> {
    value.or(alias).map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
        .ok_or_else(|| format!("missing required key {key}"))
}

#[tauri::command]
async fn jobs_enqueue_dummy(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle, seconds: u64,
) -> Result<jobs::JobRow, String> {
    enqueue_localization(state, app, move |store| store.desktop_enqueue_dummy(seconds)).await
}

#[tauri::command]
async fn jobs_enqueue_clean_vocals_v1(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle, item_id: String,
) -> Result<jobs::JobRow, String> {
    enqueue_localization(state, app, move |store| store.desktop_enqueue_clean_vocals(item_id)).await
}

#[tauri::command]
async fn jobs_enqueue_tts_preview_pyttsx3_v1(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle, item_id: String, source_track_id: String,
) -> Result<jobs::JobRow, String> {
    enqueue_localization(state, app, move |store| store.desktop_enqueue_tts_preview(item_id, source_track_id, false)).await
}

#[tauri::command]
async fn jobs_enqueue_tts_neural_local_v1(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle, item_id: String, source_track_id: String,
) -> Result<jobs::JobRow, String> {
    enqueue_localization(state, app, move |store| store.desktop_enqueue_tts_preview(item_id, source_track_id, true)).await
}

#[tauri::command]
#[allow(non_snake_case, clippy::too_many_arguments)]
async fn jobs_enqueue_experimental_voice_backend_render_v1(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle,
    item_id: Option<String>, itemId: Option<String>,
    source_track_id: Option<String>, sourceTrackId: Option<String>,
    backend_id: Option<String>, backendId: Option<String>,
    variant_label: Option<String>, variantLabel: Option<String>,
    auto_pipeline: Option<bool>, autoPipeline: Option<bool>,
    separation_backend: Option<String>, separationBackend: Option<String>,
    queue_qc: Option<bool>, queueQc: Option<bool>,
    queue_export_pack: Option<bool>, queueExportPack: Option<bool>,
) -> Result<jobs::JobRow, String> {
    let item_id = job_types_required(item_id, itemId, "itemId")?;
    let source_track_id = job_types_required(source_track_id, sourceTrackId, "sourceTrackId")?;
    let backend_id = job_types_required(backend_id, backendId, "backendId")?;
    let variant_label = variant_label.or(variantLabel);
    let auto_pipeline = auto_pipeline.or(autoPipeline).unwrap_or(true);
    let separation_backend = separation_backend.or(separationBackend);
    let queue_qc = queue_qc.or(queueQc).unwrap_or(true);
    let queue_export_pack = queue_export_pack.or(queueExportPack).unwrap_or(false);
    enqueue_localization(state, app, move |store| store.desktop_enqueue_experimental_voice_backend_render(
        item_id, source_track_id, backend_id, variant_label, auto_pipeline, separation_backend,
        queue_qc, queue_export_pack,
    )).await
}

#[tauri::command]
async fn jobs_enqueue_experimental_backend_batch_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    request: jobs::ExperimentalBackendBatchRequest,
) -> Result<jobs::ExperimentalBackendBatchQueueSummary, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| store.desktop_enqueue_experimental_backend_batch(&paths, request)).await
}

#[tauri::command]
async fn jobs_enqueue_voice_ab_preview_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    request: jobs::VoiceAbPreviewRequest,
) -> Result<jobs::VoiceAbPreviewQueueSummary, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| store.desktop_enqueue_voice_ab_preview(&paths, request)).await
}

#[tauri::command]
async fn jobs_enqueue_install_phase2_packs_v1(
    state: State<'_, Arc<SurrealTrial>>, app_state: State<'_, super::AppState>, app: tauri::AppHandle,
    force: Option<bool>,
) -> Result<serde_json::Value, String> {
    job_types_headless_installer_refusal(&app_state)?;
    let row = enqueue_localization(state, app, move |store| {
        store.desktop_enqueue_install_phase2_packs(force.unwrap_or(false))
    }).await?;
    serde_json::to_value(row).map_err(|error| error.to_string())
}

#[tauri::command]
async fn tools_tts_neural_local_v1_install(
    paths: State<'_, AppPaths>, app_state: State<'_, super::AppState>,
) -> Result<voxvulgi_engine::tools::TtsNeuralLocalV1PackStatus, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "tools_tts_neural_local_v1_install");
    job_types_headless_installer_refusal(&app_state)?;
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        voxvulgi_engine::tools::install_tts_neural_local_v1_pack(&paths).map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

/// Polled by Localization and Diagnostics while a Phase 2 install runs.
#[tauri::command]
async fn tools_phase2_transfer_status(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, job_id: String,
) -> Result<serde_json::Value, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_phase2_transfer_status(&paths, &job_id)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_benchmark_generate(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, track_id: Option<String>, trackId: Option<String>,
    goal: Option<String>,
) -> Result<voxvulgi_engine::voice_benchmarks::VoiceBenchmarkReport, String> {
    let item_id = job_types_required(item_id, itemId, "itemId")?;
    let track_id = job_types_required(track_id, trackId, "trackId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_benchmark_generate(&paths, &item_id, &track_id, goal.as_deref())
    }).await
}
