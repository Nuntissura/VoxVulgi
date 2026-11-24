// WP-0353 command parity (protection). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// YouTube protection status/history/settings, anti-bot pacing and the provider-title repair
// status, read from and written to the SurrealDB store the workers consume. The store logic is in
// `product/engine/src/surreal_parity_protection.rs`.

/// A lifted or shortened cooldown lets held YouTube work start; nudge the workers when they run.
fn protection_wake_workers(app: &tauri::AppHandle) {
    if let Some(queue) = app.try_state::<DesktopQueue>() {
        queue.workers.wake();
    }
}

#[tauri::command]
async fn youtube_protection_snapshot_get(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    history_limit: Option<usize>,
    download_request_id: String,
    enumeration_request_id: String,
    download_span_id: Option<String>,
    enumeration_span_id: Option<String>,
) -> Result<super::YoutubeProtectionSnapshot, String> {
    let paths = paths.inner().clone();
    let history_limit = history_limit.unwrap_or(100).clamp(1, 500);
    query_store(state, move |store| {
        let download_timer = super::InvokeTimer::start_with_context(
            paths.clone(),
            "youtube_protection_snapshot_download",
            Some(download_request_id.clone()),
            download_span_id,
        );
        let enumeration_timer = super::InvokeTimer::start_with_context(
            paths.clone(),
            "youtube_protection_snapshot_enumeration",
            Some(enumeration_request_id.clone()),
            enumeration_span_id,
        );
        let snapshot_started = std::time::Instant::now();
        let snapshot = store.desktop_youtube_protection_snapshot(&paths, history_limit)?;
        let elapsed = snapshot_started.elapsed();
        download_timer.phase("shared_read_transaction", elapsed);
        enumeration_timer.phase("shared_read_transaction", elapsed);
        drop(download_timer);
        drop(enumeration_timer);

        Ok(super::YoutubeProtectionSnapshot {
            download: snapshot.download,
            enumeration: snapshot.enumeration,
            download_history: snapshot.download_history,
            enumeration_history: snapshot.enumeration_history,
            request_ids: std::collections::BTreeMap::from([
                ("download".to_string(), download_request_id),
                ("enumeration".to_string(), enumeration_request_id),
            ]),
            verified_at_ms: snapshot.verified_at_ms,
        })
    })
    .await
}

#[tauri::command]
async fn youtube_protection_tuning_get(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::YoutubeCooldownSettings, String> {
    let _timer = super::InvokeTimer::start_with_context(
        paths.inner().clone(),
        "youtube_protection_tuning_get",
        request_id,
        span_id,
    );
    query_store(state, SurrealTrial::desktop_youtube_cooldown_settings).await
}

#[tauri::command]
async fn youtube_protection_tuning_set(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    settings: voxvulgi_engine::youtube_protection::YoutubeCooldownSettings,
    mutation_generation: u64,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::YoutubeCooldownSettings, String> {
    let _timer = super::InvokeTimer::start_with_context(
        paths.inner().clone(),
        "youtube_protection_tuning_set",
        request_id,
        span_id,
    );
    query_store(state, move |store| {
        super::run_youtube_protection_mutation("tuning", mutation_generation, || {
            store.desktop_set_youtube_cooldown_settings(settings, mutation_generation)
        })
    })
    .await
}

#[tauri::command]
async fn youtube_protection_tuning_reset(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    mutation_generation: u64,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::YoutubeCooldownSettings, String> {
    let _timer = super::InvokeTimer::start_with_context(
        paths.inner().clone(),
        "youtube_protection_tuning_reset",
        request_id,
        span_id,
    );
    query_store(state, move |store| {
        super::run_youtube_protection_mutation("tuning", mutation_generation, || {
            store.desktop_set_youtube_cooldown_settings(
                voxvulgi_engine::youtube_protection::YoutubeCooldownSettings::default(),
                mutation_generation,
            )
        })
    })
    .await
}

// WP-0257 (#3/#4): operator-tunable anti-bot pacing (Options -> Anti-bot pacing).
#[tauri::command]
async fn antibot_pacing_get(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<jobs::AntiBotPacingSettings, String> {
    query_store(state, SurrealTrial::desktop_antibot_pacing).await
}

#[tauri::command]
async fn antibot_pacing_set(
    state: State<'_, Arc<SurrealTrial>>,
    settings: jobs::AntiBotPacingSettings,
    mutation_generation: u64,
) -> Result<jobs::AntiBotPacingSettings, String> {
    query_store(state, move |store| {
        super::run_youtube_protection_mutation("pacing", mutation_generation, || {
            store.desktop_set_antibot_pacing(settings, mutation_generation)
        })
    })
    .await
}

#[tauri::command]
async fn provider_metadata_repair_status(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<voxvulgi_engine::provider_metadata::ProviderTitleRepairStatus, String> {
    query_store(state, SurrealTrial::desktop_provider_title_repair_status).await
}

#[tauri::command]
async fn provider_metadata_repair_page(
    state: State<'_, Arc<SurrealTrial>>,
    limit: Option<usize>,
) -> Result<voxvulgi_engine::provider_metadata::ProviderTitleRepairPageReceipt, String> {
    query_store(state, move |store| store.desktop_provider_title_repair_page(limit.unwrap_or(200))).await
}

#[tauri::command]
async fn provider_metadata_repair_reset(
    state: State<'_, Arc<SurrealTrial>>,
    confirmation: String,
) -> Result<(), String> {
    if confirmation.trim() != "RESET_PROVIDER_TITLE_REPAIR_CHECKPOINT" {
        return Err(
            "provider metadata repair reset requires RESET_PROVIDER_TITLE_REPAIR_CHECKPOINT"
                .to_string(),
        );
    }
    query_store(state, SurrealTrial::desktop_reset_provider_title_repair_checkpoint).await
}

#[tauri::command]
async fn youtube_protection_status_get(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    operation: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::YoutubeProtectionStatus, String> {
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(
        paths.clone(),
        "youtube_protection_status_get",
        request_id,
        span_id,
    );
    timer.phase("blocking_dispatch", Duration::ZERO);
    let recorder = timer.phase_recorder();
    query_store(state, move |store| {
        let started = std::time::Instant::now();
        let result = store.desktop_youtube_protection_status(&paths, operation.as_deref());
        recorder.phase("policy_db_and_provider_health", started.elapsed());
        result
    })
    .await
}

#[tauri::command]
async fn youtube_protection_history_get(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    operation: Option<String>,
    limit: Option<usize>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::DownloaderPolicyHistory, String> {
    // Download and enumeration share one policy-state/history scope (WP-0321 S4).
    let _ = operation;
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(
        paths.clone(),
        "youtube_protection_history_get",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    query_store(state, move |store| {
        let started = std::time::Instant::now();
        let result = store.desktop_youtube_protection_history(&paths, limit.unwrap_or(100));
        recorder.phase("policy_history_page", started.elapsed());
        result
    })
    .await
}

#[tauri::command]
async fn youtube_protection_history_export(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    operation: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::YoutubeProtectionHistoryExportReceipt, String> {
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(
        paths.clone(),
        "youtube_protection_history_export",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    query_store(state, move |store| {
        let started = std::time::Instant::now();
        let result = store.desktop_youtube_protection_history_export(&paths, operation.as_deref());
        recorder.phase("policy_export_stream", started.elapsed());
        result
    })
    .await
}

#[tauri::command]
async fn youtube_protection_history_reset(
    app: tauri::AppHandle,
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    operation: Option<String>,
    mutation_generation: u64,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::DownloaderHistoryResetReceipt, String> {
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(
        paths.clone(),
        "youtube_protection_history_reset",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let receipt = query_store(state, move |store| {
        let started = std::time::Instant::now();
        // Download and enumeration batches are one operator reset intent. A newer first batch
        // invalidates every older continuation, including the other policy sub-operation.
        let result = super::run_youtube_protection_mutation("history_reset", mutation_generation, || {
            store.desktop_youtube_protection_history_reset(&paths, operation.as_deref(), mutation_generation)
        });
        recorder.phase("policy_reset_batch", started.elapsed());
        result
    })
    .await?;
    protection_wake_workers(&app);
    Ok(receipt)
}

#[tauri::command]
async fn youtube_protection_history_replay(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    operation: Option<String>,
    limit: Option<usize>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<voxvulgi_engine::youtube_protection::DownloaderPolicyReplayReceipt, String> {
    // The SQLite replay ignores both arguments as well: it always walks the whole shared scope.
    let _ = (operation, limit);
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(
        paths.clone(),
        "youtube_protection_history_replay",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    query_store(state, move |store| {
        let started = std::time::Instant::now();
        let result = store.desktop_youtube_protection_history_replay(&paths);
        recorder.phase("policy_replay", started.elapsed());
        result
    })
    .await
}

#[tauri::command]
async fn youtube_protection_return_to_baseline(
    app: tauri::AppHandle,
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    operation: Option<String>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<jobs::YoutubeProtectionStatus, String> {
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(
        paths.clone(),
        "youtube_protection_return_to_baseline",
        request_id,
        span_id,
    );
    let recorder = timer.phase_recorder();
    let status = query_store(state, move |store| {
        let started = std::time::Instant::now();
        let result = store.desktop_youtube_protection_return_to_baseline(&paths, operation.as_deref());
        recorder.phase("policy_mutation", started.elapsed());
        result
    })
    .await?;
    protection_wake_workers(&app);
    Ok(status)
}

#[tauri::command]
async fn youtube_controlled_probe(
    app: tauri::AppHandle,
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
) -> Result<serde_json::Value, String> {
    let paths = paths.inner().clone();
    let snapshot = query_store(state, move |store| {
        serde_json::to_value(store.desktop_youtube_controlled_probe(&paths)?).map_err(|error| error.to_string())
    })
    .await?;
    protection_wake_workers(&app);
    Ok(snapshot)
}
