// WP-0353 command parity (diagnostics). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.

/// Shown wherever the SQLite runtime contract carried a policy name. The Diagnostics panel
/// replaces the underscores by spaces.
const DIAGNOSTICS_NOT_APPLICABLE_POLICY: &str = "not_applicable_to_the_SurrealDB_store";
const DIAGNOSTICS_CHECKPOINT_NOT_APPLICABLE: &str =
    "A passive WAL checkpoint is not applicable to the SurrealDB store. This profile no longer uses the SQLite database, so no checkpoint was run.";

fn diagnostics_store_dir(paths: &AppPaths) -> PathBuf {
    paths.base_dir.join(voxvulgi_engine::surreal_parity_diagnostics::DIAGNOSTICS_STORE_DIR_NAME)
}

/// The SQLite admission service does not exist in this build. Every admission, WAL and
/// checkpoint field carries its neutral value and the database path names the SurrealDB store.
fn diagnostics_database_runtime_status(paths: &AppPaths) -> super::DatabaseRuntimeStatus {
    use voxvulgi_engine::database_status;
    let database_path = diagnostics_store_dir(paths);
    let checkpoint_maintenance = database_status::CheckpointMaintenanceHealth {
        enabled: false,
        owner_state: "not applicable (SurrealDB store)".into(),
        last_cycle_at_ms: None,
        cycle_age_ms: None,
        consecutive_errors: 0,
        last_error: None,
        last_checkpoint: None,
        backlog_bytes: None,
        backlog_warning: false,
        writer_backpressure: None,
        physical_wal_bytes: 0,
        max_physical_wal_bytes: 0,
        cycles: 0,
    };
    super::DatabaseRuntimeStatus {
        snapshot: database_status::DatabaseRuntimeSnapshot {
            connection_reuse: None,
            checkpoint_maintenance: checkpoint_maintenance.clone(),
            database_path: database_path.clone(),
            sqlite_version: String::new(),
            sqlite_version_number: 0,
            sqlite_source_id: String::new(),
            writer_capacity: 0,
            waiting_writers: 0,
            writer_active: false,
            read_executor_limit: 0,
            read_admission_capacity: 0,
            active_readers: 0,
            waiting_readers: 0,
            shutting_down: false,
            active_operations: Vec::new(),
            recent_receipts: Vec::new(),
        },
        wal_health: database_status::WalHealth {
            connection_reuse: None,
            checkpoint_maintenance,
            database_path,
            wal_path: PathBuf::new(),
            wal_bytes: 0,
            shm_bytes: 0,
            active_readers: 0,
            writer_active: false,
            waiting_writers: 0,
            oldest_reader_age_ms: None,
            long_reader_candidates: Vec::new(),
            last_checkpoint: None,
        },
        contract: super::DatabaseRuntimeContract {
            writer_queue_capacity: 0,
            writer_admission_timeout_ms: 0,
            writer_fairness_policy: DIAGNOSTICS_NOT_APPLICABLE_POLICY,
            writer_batch_max_operations: 0,
            read_executor_limit: 0,
            read_admission_capacity: 0,
            read_admission_timeout_ms: 0,
            long_reader_warning_ms: 0,
            shutdown_drain_timeout_ms: 0,
            checkpoint_policy: DIAGNOSTICS_NOT_APPLICABLE_POLICY,
            cancellation_policy: DIAGNOSTICS_NOT_APPLICABLE_POLICY,
            idempotent_retry_limit: 0,
            operation_receipt_capacity: 0,
        },
    }
}

/// Polled by the Diagnostics page: builds the answer from the profile path alone and sends no
/// query to the store.
#[tauri::command]
async fn database_runtime_status(
    paths: State<'_, AppPaths>,
) -> Result<super::DatabaseRuntimeStatus, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "database_runtime_status");
    Ok(diagnostics_database_runtime_status(&paths))
}

/// Diagnostics installer panel: the state file is checked against the migrated job instead of
/// the retired SQLite database.
#[tauri::command]
async fn tools_phase2_packs_install_latest_state(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, job_id: Option<String>,
) -> Result<super::Phase2InstallLatestState, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        super::phase2_install_latest_state_with(&paths, job_id.as_deref(), |id| {
            Ok(store.desktop_jobs_progress_many(&[id.to_owned()])?.pop())
        })
    }).await
}

#[tauri::command]
async fn database_checkpoint_passive(
    paths: State<'_, AppPaths>,
) -> Result<voxvulgi_engine::database_status::WalCheckpointReceipt, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "database_checkpoint_passive");
    Err(DIAGNOSTICS_CHECKPOINT_NOT_APPLICABLE.into())
}

struct DiagnosticsSnapshotRequest {
    paths: AppPaths,
    app_name: String,
    app_version: String,
    startup: super::StartupStatus,
    installed: bool,
    providers_enabled: bool,
    direct_video_enabled: bool,
}

impl DiagnosticsSnapshotRequest {
    fn new(
        app: &tauri::AppHandle, state: &super::AppState, paths: &AppPaths, startup: Startup,
    ) -> Result<Self, String> {
        let package = app.package_info();
        let (providers_enabled, direct_video_enabled) = app.try_state::<DesktopQueue>()
            .map_or((false, false), |queue| {
                (queue.workers.providers_enabled(), queue.workers.direct_video_enabled())
            });
        Ok(Self {
            paths: paths.clone(),
            app_name: package.name.to_string(),
            app_version: package.version.to_string(),
            // The startup tracker is the one non-database part of the shared app state.
            startup: super::current_startup_status(state)?,
            installed: startup == Startup::Installed,
            providers_enabled,
            direct_video_enabled,
        })
    }
}

/// SurrealDB counterpart of `build_diagnostics_app_state_snapshot`: the tool, model, storage and
/// trace sections come from the same profile readers; jobs, tracks and library counts come from
/// the store.
fn diagnostics_build_app_state_snapshot(
    store: &SurrealTrial, request: DiagnosticsSnapshotRequest,
) -> Result<super::DiagnosticsAppStateSnapshot, String> {
    use voxvulgi_engine::{diagnostics, tools, voice_backend_adapters, voice_backends};
    let DiagnosticsSnapshotRequest {
        paths, app_name, app_version, startup, installed, providers_enabled, direct_video_enabled,
    } = request;
    let paths = &paths;
    let app = super::DiagnosticsInfo {
        app_data_dir: paths.base_dir.to_string_lossy().to_string(),
        runtime: paths.runtime_provenance(),
        db_path: diagnostics_store_dir(paths).to_string_lossy().to_string(),
        app_name,
        app_version,
        engine_version: diagnostics::engine_version().to_string(),
    };
    // Same roots the Downloads settings report in this build (`downloads_dir_status`).
    let download_roots = if installed {
        super::build_download_dir_status(paths)?
    } else {
        copied_profile_downloads_dir_status(paths)
    };
    let diagnostics_trace_dir = super::build_diagnostics_trace_dir_status(paths)?;
    let ffmpeg = tools::ffmpeg_tools_status(paths);
    let ytdlp = tools::ytdlp_tools_status(paths);
    let js_runtime = tools::js_runtime_tools_status(paths);
    let python = tools::python_toolchain_status(paths);
    let portable_python = tools::portable_python_status(paths);
    let spleeter = tools::spleeter_pack_status(paths);
    let demucs = tools::demucs_pack_status(paths);
    let diarization = tools::diarization_pack_status(paths);
    let tts_preview = tools::tts_preview_pack_status(paths);
    let tts_neural_local_v1 = tools::tts_neural_local_v1_pack_status(paths);
    let tts_voice_preserving_local_v1 = tools::tts_voice_preserving_local_v1_pack_status(paths);
    let voice_backend_catalog = voice_backends::backend_catalog(paths);
    let voice_backend_recommendation = voice_backends::recommend_backend(paths, Default::default());
    let voice_backend_adapter_count = voice_backend_adapters::list_voice_backend_adapters(paths)
        .map(|rows| rows.len())
        .unwrap_or(0);
    let models = voxvulgi_engine::models::ModelStore::new(paths.clone())
        .inventory()
        .map_err(|error| error.to_string())?;
    let performance_tier = tools::performance_tier_status(paths);
    let batch_on_import_rules =
        config::load_batch_on_import_rules(paths).map_err(|error| error.to_string())?;
    let optional_diarization_backend = config::load_optional_diarization_backend_status(paths)
        .map_err(|error| error.to_string())?;
    let storage = diagnostics::storage_breakdown(paths).map_err(|error| error.to_string())?;
    let thumbnail_cache = library::thumbnail_cache_status(paths).map_err(|error| error.to_string())?;
    let queue = store.desktop_diagnostics_job_queue()?;
    let jobs = super::DiagnosticsJobQueueSnapshot {
        total: queue.total,
        queued: queue.queued,
        running: queue.running,
        succeeded: queue.succeeded,
        failed: queue.failed,
        canceled: queue.canceled,
        active_batch_count: queue.active_batch_count,
        recent_failures: queue.recent_failures.into_iter().map(|failure| {
            super::DiagnosticsRecentJobFailure {
                id: failure.id,
                job_type: failure.job_type,
                item_id: failure.item_id,
                created_at_ms: failure.created_at_ms,
                error: failure.error,
            }
        }).collect(),
    };
    // Same producer as `jobs_track_runtime_get`; it carries the queue and recurring pause state.
    let jobs_tracks = store.desktop_jobs_track_runtime(paths, providers_enabled, direct_video_enabled)?;
    let counts = store.desktop_diagnostics_library()?;
    let key_counts = |rows: Vec<voxvulgi_engine::surreal_parity_diagnostics::DesktopDiagnosticsKeyCount>| {
        rows.into_iter()
            .map(|row| super::DiagnosticsKeyCount { key: row.key, count: row.count })
            .collect::<Vec<_>>()
    };
    let library = super::DiagnosticsLibrarySnapshot {
        total_items: counts.total_items,
        by_source_type: key_counts(counts.by_source_type),
        by_provider: key_counts(counts.by_provider),
        subtitle_track_count: counts.subtitle_track_count,
        translated_en_track_count: counts.translated_en_track_count,
        item_speaker_count: counts.item_speaker_count,
        item_voice_plan_count: counts.item_voice_plan_count,
        voice_template_count: counts.voice_template_count,
        voice_cast_pack_count: counts.voice_cast_pack_count,
        voice_library_profile_count: counts.voice_library_profile_count,
        youtube_subscription_count: counts.youtube_subscription_count,
        instagram_subscription_count: counts.instagram_subscription_count,
    };
    let recent_trace = super::read_recent_diagnostics_trace_entries(paths, 40)?;
    let feature_health = super::build_feature_health_rows(
        paths,
        &startup,
        &ffmpeg,
        &ytdlp,
        &js_runtime,
        &python,
        &tts_neural_local_v1,
        &tts_voice_preserving_local_v1,
        &models,
        &diagnostics_trace_dir,
        &jobs,
    );

    Ok(super::DiagnosticsAppStateSnapshot {
        generated_at_ms: super::now_epoch_ms_i64(),
        app,
        startup,
        download_roots,
        diagnostics_trace_dir,
        ffmpeg,
        ytdlp,
        js_runtime,
        python,
        portable_python,
        spleeter,
        demucs,
        diarization,
        tts_preview,
        tts_neural_local_v1,
        tts_voice_preserving_local_v1,
        voice_backend_catalog,
        voice_backend_recommendation,
        voice_backend_adapter_count,
        models,
        performance_tier,
        batch_on_import_rules,
        optional_diarization_backend,
        storage,
        thumbnail_cache,
        jobs,
        jobs_tracks,
        library,
        recent_trace,
        feature_health,
    })
}

#[tauri::command]
async fn diagnostics_app_state_snapshot(
    app: tauri::AppHandle,
    state: State<'_, super::AppState>,
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    startup: State<'_, Startup>,
) -> Result<super::DiagnosticsAppStateSnapshot, String> {
    let request = DiagnosticsSnapshotRequest::new(&app, &state, &paths, *startup.inner())?;
    query_store(store, move |store| diagnostics_build_app_state_snapshot(store, request)).await
}

#[tauri::command]
async fn diagnostics_export_app_state_snapshot(
    app: tauri::AppHandle,
    state: State<'_, super::AppState>,
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    startup: State<'_, Startup>,
    out_path: String,
) -> Result<super::DiagnosticsAppStateSnapshotExport, String> {
    let out_path = out_path.trim().to_string();
    if out_path.is_empty() {
        return Err("out_path is empty".to_string());
    }
    let out_path = PathBuf::from(out_path);
    voxvulgi_engine::surreal_parity_diagnostics::diagnostics_export_destination_allowed(&paths, &out_path)?;
    let request = DiagnosticsSnapshotRequest::new(&app, &state, &paths, *startup.inner())?;
    query_store(store, move |store| {
        let snapshot = diagnostics_build_app_state_snapshot(store, request)?;
        super::write_diagnostics_app_state_snapshot_exports(&snapshot, &out_path)
    }).await
}

#[tauri::command]
async fn diagnostics_export_bundle(
    app: tauri::AppHandle,
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    out_path: String,
) -> Result<voxvulgi_engine::diagnostics::DiagnosticsBundleResult, String> {
    let out_path = out_path.trim().to_string();
    if out_path.is_empty() {
        return Err("out_path is empty".to_string());
    }
    let package = app.package_info();
    let app_name = package.name.to_string();
    let app_version = package.version.to_string();
    let paths = paths.inner().clone();
    query_store(store, move |store| {
        store.desktop_export_diagnostics_bundle(&paths, Path::new(&out_path), &app_name, &app_version)
    }).await
}
