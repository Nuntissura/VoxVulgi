use std::{path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock}, thread::JoinHandle, time::Duration};

use tauri::{Manager, State};
use voxvulgi_engine::{
    config, image_batch, instagram_subscriptions, jobs, library, localization_workspace_query::WorkspacePage,
    paths::AppPaths, speakers, subscriptions, tiktok_subscriptions,
    subtitle_tracks, surreal_trial::{SurrealTrial, VerifiedMigration},
    surreal_desktop_localization::DesktopSpeakerUpdate, surreal_trial_workers::SurrealTrialWorkers,
    video_libraries::VideoLibraryRow, voice_library, voice_plans,
};
use voxvulgi_engine::surreal_desktop_dub::{DesktopDubMixOptions, DesktopDubMuxOptions};

use super::{desktop_bootstrap::DesktopBootstrap, ui_preferences};

#[cfg(windows)]
use voxvulgi_engine::surreal_desktop_runtime::DesktopSurrealRuntime;

#[cfg(windows)]
#[path = "surreal_desktop_first_launch.rs"]
mod first_launch;

#[path = "surreal_desktop_bridge.rs"]
mod bridge;
#[path = "surreal_desktop_provider_probe.rs"]
mod provider_probe;
#[path = "surreal_desktop_sign_in_window.rs"]
mod sign_in_window;
#[path = "sourcebook_tiles.rs"]
mod sourcebook_tiles;
#[path = "sourcebook_commands.rs"]
mod sourcebook_commands;
#[path = "sourcebook_face_review.rs"]
mod sourcebook_face_review;
#[path = "sourcebook_face_batch.rs"]
mod sourcebook_face_batch;
#[path = "sourcebook_stills.rs"]
mod sourcebook_stills;
#[path = "sourcebook_facial_inference.rs"]
mod sourcebook_facial_inference;
#[path = "sourcebook_buckets.rs"]
mod sourcebook_buckets;
#[path = "sourcebook_frames.rs"]
mod sourcebook_frames;
#[path = "sourcebook_jobs.rs"]
mod sourcebook_jobs;
#[path = "agent_seats.rs"] pub(super) mod agent_seats;
// SurrealDB-native replacements for shared commands (see the note in the first file).
include!("surreal_desktop_commands.rs");
include!("surreal_desktop_commands_jobs_read.rs");
include!("surreal_desktop_commands_jobs_write.rs");
include!("surreal_desktop_commands_library.rs");
include!("surreal_desktop_commands_archive_admin.rs");
include!("archive_reconciliation.rs");
include!("surreal_desktop_commands_voice_library.rs");
include!("surreal_desktop_commands_voice_templates.rs");
include!("surreal_desktop_commands_protection.rs");
include!("surreal_desktop_commands_diagnostics.rs");
include!("surreal_desktop_commands_media_cleanup.rs");
include!("surreal_desktop_commands_job_types.rs");
include!("surreal_desktop_commands_root_rebind.rs");
include!("surreal_desktop_commands_library_transfer.rs");
include!("surreal_desktop_commands_runtime_settings.rs");
include!("surreal_desktop_commands_installed_sources.rs");
pub(super) use bridge::bridge_route;

static MIGRATION: OnceLock<VerifiedMigration> = OnceLock::new();
static PROFILE_KIND: OnceLock<&str> = OnceLock::new();
pub(super) const INSTALLED_PROOF_FLAG: &str = "--surreal-installed-profile-proof";

struct DesktopStartupWorker(Mutex<Option<JoinHandle<()>>>);

struct DesktopQueue {
    workers: Arc<SurrealTrialWorkers>,
    _ownership: std::fs::File,
}

#[tauri::command]
async fn jobs_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, limit: usize, offset: usize,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_list");
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || store.desktop_list_jobs(limit, offset))
        .await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn jobs_list_live(state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_list_live");
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || store.desktop_list_jobs_live(2_000, 2_000, 1_000))
        .await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn jobs_overview(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, view: Option<String>, track: Option<String>,
    request_id: Option<String>, span_id: Option<String>,
) -> Result<jobs::JobsOverviewSnapshot, String> {
    let timer = super::InvokeTimer::start_with_context(paths.inner().clone(), "jobs_overview", request_id, span_id);
    measured_store(&timer, state, "store_request", move |store| {
        store.desktop_jobs_overview(view.as_deref(), track.as_deref())
    }).await
}

#[tauri::command]
async fn jobs_groups_page(
    state: State<'_, Arc<SurrealTrial>>, query: String, limit: usize, offset: usize,
    track: Option<String>, subscription_id: Option<String>, status: Option<String>, extra_filter: Option<String>,
) -> Result<jobs::JobGroupPage, String> {
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || store.desktop_jobs_groups_page(
        &query, limit, offset, track.as_deref(), subscription_id.as_deref(), status.as_deref(),
        extra_filter.as_deref(),
    )).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn jobs_group_members(
    state: State<'_, Arc<SurrealTrial>>, query: String, group_key: String,
    track: Option<String>, subscription_id: Option<String>, status: Option<String>, extra_filter: Option<String>,
) -> Result<Vec<jobs::JobGroupMember>, String> {
    query_store(state, move |store| store.desktop_jobs_group_members(
        &query, &group_key, track.as_deref(), subscription_id.as_deref(),
        status.as_deref(), extra_filter.as_deref(),
    )).await
}

#[tauri::command]
async fn jobs_progress_many(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, job_ids: Vec<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_progress_many");
    query_store(state, move |store| store.desktop_jobs_progress_many(&job_ids)).await
}

#[tauri::command]
async fn jobs_track_activity(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, track: String, limit: usize, offset: usize,
) -> Result<jobs::JobsTrackActivityPage, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_track_activity");
    let permit = super::JOB_ACTIVITY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    query_store(state, move |store| {
        let _permit = permit;
        store.desktop_jobs_track_activity(&track, limit, offset)
    }).await
}

#[tauri::command]
async fn jobs_track_runtime_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
) -> Result<jobs::JobTracksRuntimeSnapshot, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_track_runtime_get");
    let (providers, fixtures) = app.try_state::<DesktopQueue>().map_or((false, false), |queue| {
        (queue.workers.providers_enabled(), queue.workers.direct_video_enabled())
    });
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_jobs_track_runtime(&paths, providers, fixtures)).await
}

#[tauri::command]
async fn jobs_queued_download_batch_ids(
    state: State<'_, Arc<SurrealTrial>>, batch_id: String,
) -> Result<Vec<String>, String> {
    query_store(state, move |store| store.desktop_queued_download_batch_ids(&batch_id)).await
}

#[tauri::command]
async fn jobs_activity_page(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    source: String, view: String, offset: usize, limit: usize,
) -> Result<serde_json::Value, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_activity_page");
    let permit = super::JOB_ACTIVITY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        let _permit = permit;
        store.desktop_operator_activity_page(&paths, &source, &view, offset, limit)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_detail(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, job_id: Option<String>, jobId: Option<String>,
) -> Result<jobs::JobDetail, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_detail");
    let id = job_id.or(jobId).map(|id| id.trim().to_owned()).filter(|id| !id.is_empty())
        .ok_or("missing required key jobId")?;
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || store.desktop_job_detail(&id))
        .await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn library_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, limit: usize, offset: usize, file_status: Option<String>,
) -> Result<Vec<library::LibraryItem>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_list");
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || store.desktop_list_library_items(limit, offset, file_status.as_deref()))
        .await.map_err(|error| error.to_string())?
}

fn library_ids(ids: Vec<String>) -> Vec<String> {
    ids.into_iter().map(|id| id.trim().to_owned()).filter(|id| !id.is_empty()).take(200).collect()
}

#[tauri::command]
async fn library_query_rows(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_ids: Vec<String>,
    search_query: Option<String>, request_id: Option<String>, span_id: Option<String>,
) -> Result<Vec<library::HydratedLibraryItem>, String> {
    let timer = super::InvokeTimer::start_with_context(paths.inner().clone(), "library_query_rows", request_id, span_id);
    measured_store(&timer, state, "store_request", move |store| {
        store.desktop_library_query_rows(&item_ids, search_query.as_deref())
    }).await
}

#[tauri::command]
async fn library_collection_snapshot(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, options: library::LibraryQueryOptions,
    include_grouping: bool, request_id: Option<String>, span_id: Option<String>,
) -> Result<library::LibraryCollectionSnapshot, String> {
    let timer = super::InvokeTimer::start_with_context(
        paths.inner().clone(), "library_collection_snapshot", request_id, span_id,
    );
    // One library projection runs at a time; a second one waits here, not on a blocking thread.
    let permit_requested = std::time::Instant::now();
    let permit = super::library_query_rows::LIBRARY_PROJECTION.acquire().await.map_err(|error| error.to_string())?;
    timer.phase("projection_permit_wait", permit_requested.elapsed());
    let paths = paths.inner().clone();
    measured_store(&timer, state, "store_request", move |store| {
        let _permit = permit;
        store.desktop_library_collection_snapshot_with_paths(&options, include_grouping, Some(&paths))
    }).await
}

#[tauri::command]
async fn library_selection_snapshot(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, file_status: Option<String>, query: Option<String>,
    media_type: Option<String>, source: Option<String>, single_video_only: Option<bool>,
    sort_by: Option<String>, direction: Option<String>, favorite_item_ids: Option<Vec<String>>,
    source_subscription_id: Option<String>, loose_videos_only: Option<bool>,
) -> Result<library::LibrarySelectionSnapshot, String> {
    let options = library::LibraryQueryOptions {
        file_status, query, media_type, source, single_video_only: single_video_only.unwrap_or(false),
        sort_by, direction, favorite_item_ids, source_subscription_id,
        loose_videos_only: loose_videos_only.unwrap_or(false), ..Default::default()
    };
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_library_selection_snapshot_with_paths(&options, Some(&paths))).await
}

/// Stops or resumes one subscription on any lane (`youtube`, `instagram`, `tiktok`, `image`).
#[tauri::command]
async fn subscription_set_stopped(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>,
    provider: String, id: String, stopped: bool,
) -> Result<voxvulgi_engine::surreal_desktop_subscription_stop::SubscriptionStopReceipt, String> {
    let receipt = query_store(state, move |store| {
        store.desktop_set_subscription_stopped(&provider, &id, stopped, "operator")
    }).await?;
    if let Some(queue) = app.try_state::<DesktopQueue>() { queue.workers.wake(); }
    Ok(receipt)
}

#[tauri::command]
async fn playlist_exclusion_page(
    state: State<'_, Arc<SurrealTrial>>, service: Option<String>, subscription_id: String, query: String,
    excluded: bool, offset: u32, limit: u32,
) -> Result<voxvulgi_engine::playlist_exclusions::PlaylistExclusionPage, String> {
    query_store(state, move |store| store.desktop_playlist_exclusion_page(
        service.as_deref().unwrap_or("youtube"), &subscription_id, &query, excluded, offset, limit,
    )).await
}

#[tauri::command]
async fn playlist_exclusion_matching_ids(
    state: State<'_, Arc<SurrealTrial>>, service: Option<String>, subscription_id: String, query: String,
) -> Result<Vec<String>, String> {
    query_store(state, move |store| store.desktop_playlist_exclusion_matching_ids(
        service.as_deref().unwrap_or("youtube"), &subscription_id, &query,
    )).await
}

#[tauri::command]
async fn playlist_exclude_selected(
    state: State<'_, Arc<SurrealTrial>>, service: Option<String>, subscription_id: String, media_ids: Vec<String>,
) -> Result<voxvulgi_engine::playlist_exclusions::PlaylistExclusionReceipt, String> {
    query_store(state, move |store| store.desktop_playlist_exclude_selected(
        service.as_deref().unwrap_or("youtube"), &subscription_id, &media_ids,
    )).await
}

/// Undoes the removal of one video, post or image: it may be downloaded again.
#[tauri::command]
async fn downloads_allow_again(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, url: String,
) -> Result<bool, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_allow_downloads_again(&paths, &url)).await
}

#[tauri::command]
async fn playlist_restore_selected(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle, paths: State<'_, AppPaths>,
    service: Option<String>, subscription_id: String, selections: Vec<jobs::PlaylistRestoreSelection>,
) -> Result<jobs::PlaylistRestoreReceipt, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let result = query_store(state, move |store| {
        store.desktop_playlist_restore_selected_in(
            &paths, service.as_deref().unwrap_or("youtube"), &subscription_id, selections,
        )
    }).await?;
    queue.workers.wake();
    Ok(result)
}

#[tauri::command]
async fn library_subscription_removal_history(
    state: State<'_, Arc<SurrealTrial>>, subscription_id: String, query: String, offset: u32, limit: u32,
) -> Result<library::LibraryRemovalPage, String> {
    query_store(state, move |store| store.desktop_library_removal_history(&subscription_id, &query, offset, limit)).await
}

#[tauri::command]
async fn library_file_actions(
    state: State<'_, Arc<SurrealTrial>>, item_ids: Vec<String>,
) -> Result<serde_json::Value, String> {
    query_store(state, move |store| store.desktop_library_file_actions(&item_ids)).await
}

#[tauri::command]
async fn library_file_delete(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_ids: Vec<String>, mode: String, network_confirmed_item_ids: Option<Vec<String>>,
    confirmed_files: Vec<library::LibraryFileDeletePlanFile>,
) -> Result<library::LibraryFileDeleteReceipt, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_file_delete");
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_delete_library_files_with_plan(
        &paths, &item_ids, &mode, &network_confirmed_item_ids.unwrap_or_default(), Some(&confirmed_files),
    )).await
}

/// Where the files of a delete request are. Read only.
#[tauri::command]
async fn library_file_delete_plan(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_ids: Vec<String>,
) -> Result<library::LibraryFileDeletePlan, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_library_delete_plan(&paths, &item_ids)).await
}

#[tauri::command]
async fn library_operator_deleted_redownload(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_ids: Vec<String>, subscription_id: Option<String>,
) -> Result<jobs::ManualDeletedRedownloadReceipt, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_operator_deleted_redownload");
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let receipt = query_store(state, move |store| store.desktop_manual_deleted_redownload(
        &paths, &item_ids, subscription_id.as_deref(),
    )).await?;
    queue.workers.wake();
    Ok(receipt)
}

async fn query_store<T: Send + 'static>(
    state: State<'_, Arc<SurrealTrial>>,
    query: impl FnOnce(&SurrealTrial) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || query(&store))
        .await.map_err(|error| error.to_string())?
}

/// `query_store` for a command whose time must be attributable when the window stalls. It
/// records, as `command_phase` rows carrying the timer's invocation, request and span identity,
/// the three places such a command can spend its time: the wait for a blocking thread
/// (`dispatch_queue_wait`), the store work named by the caller (the HTTP round trips to the
/// SurrealDB server and the mapping of their answers), and the serialization of the answer for
/// the WebView (`serialization`).
async fn measured_store<T: serde::Serialize + Send + 'static>(
    timer: &super::InvokeTimer,
    state: State<'_, Arc<SurrealTrial>>,
    store_phase: &'static str,
    query: impl FnOnce(&SurrealTrial) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let phase_recorder = timer.phase_recorder();
    let store = Arc::clone(&state);
    let queued_at = std::time::Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        phase_recorder.phase("dispatch_queue_wait", queued_at.elapsed());
        let store_started = std::time::Instant::now();
        let result = query(&store);
        phase_recorder.phase(store_phase, store_started.elapsed());
        result
    })
    .await
    .map_err(|error| error.to_string())?;
    let serialization_started = std::time::Instant::now();
    let _ = serde_json::to_vec(&result);
    timer.phase("serialization", serialization_started.elapsed());
    result
}

#[tauri::command]
async fn library_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String,
) -> Result<library::LibraryItem, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_get");
    query_store(state, move |store| store.desktop_get_library_item(&item_id)).await
}

#[tauri::command]
async fn localization_workspace_query(
    state: State<'_, Arc<SurrealTrial>>, offset: usize, limit: usize,
) -> Result<WorkspacePage, String> {
    query_store(state, move |store| store.desktop_localization_workspace(offset, limit)).await
}

#[tauri::command]
async fn localization_workspace_list(
    state: State<'_, Arc<SurrealTrial>>, offset: usize, limit: usize,
) -> Result<Vec<library::LibraryItem>, String> {
    Ok(localization_workspace_query(state, offset, limit).await?.items)
}

fn copied_localization_outputs(
    store: &SurrealTrial, paths: &AppPaths, item_ids: &[String],
) -> Result<Vec<super::ItemOutputs>, String> {
    use voxvulgi_engine::surreal_desktop_localization::{localization_media_input, localization_preview_profile_path};
    store.desktop_localization_home_rows(item_ids)?.into_iter().map(|row| {
        let preview = localization_preview_profile_path(paths, &row.item_id, row.preview);
        let mux_path = match &preview {
            Ok(Some(path)) => path.clone(),
            Ok(None) => paths.derived_item_dir(&row.item_id).join("dub_preview/mux_dub_preview_v1.mkv"),
            Err(_) => std::path::PathBuf::new(),
        };
        let stored_media = row.source_media_path.clone();
        let mut outputs = super::build_localization_home_outputs_from_records(
            paths, &row.item_id, &row.tracks, &row.recent_jobs,
            row.source_media_path.map(std::path::PathBuf::from), mux_path,
            row.native_mix.as_ref(), row.native_export.as_ref(), true,
        );
        // The installed profile keeps its library outside the profile folder; a copy profile
        // resolves nothing here that the in-profile check above did not already accept.
        if !outputs.source_media_exists {
            if let Some(media) = stored_media.and_then(|stored| localization_media_input(paths, &stored).ok()) {
                outputs.source_media_path = media.to_string_lossy().into_owned();
                outputs.source_media_exists = true;
            }
        }
        if let Err(error) = preview {
            outputs.terminal_state = "failed".into();
            outputs.terminal_summary = "Preview unavailable".into();
            outputs.terminal_detail = error.clone();
            outputs.terminal_error = Some(error);
            outputs.deliverable_path = None;
            outputs.deliverable_exists = false;
        } else if let Some(continuation) = row.continuation {
            outputs.terminal_summary = if continuation.state == "voice_plan" {
                "Voice plan needs input".into()
            } else { "Localization could not continue".into() };
            outputs.terminal_state = if continuation.state == "voice_plan" { "waiting".into() } else { "failed".into() };
            outputs.terminal_detail = continuation.reason.clone();
            outputs.terminal_error = (continuation.state != "voice_plan").then_some(continuation.reason);
        }
        Ok(outputs)
    }).collect()
}

#[tauri::command]
#[allow(non_snake_case)]
async fn localization_home_item_outputs(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_ids: Option<Vec<String>>, itemIds: Option<Vec<String>>,
) -> Result<Vec<super::ItemOutputs>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "localization_home_item_outputs");
    let ids: Vec<_> = library_ids(item_ids.or(itemIds).unwrap_or_default()).into_iter().take(40).collect();
    let paths = paths.inner().clone();
    query_store(state, move |store| copied_localization_outputs(store, &paths, &ids)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_outputs(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>,
) -> Result<super::ItemOutputs, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "item_outputs");
    let id = item_id.or(itemId).filter(|id| !id.trim().is_empty()).ok_or("missing required key itemId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        copied_localization_outputs(store, &paths, &[id.trim().to_owned()])?.pop()
            .ok_or_else(|| "Missing Localization Studio output status".to_owned())
    }).await
}

fn copied_dub_artifacts(
    store: &SurrealTrial, paths: &AppPaths, item_id: &str,
) -> Result<Vec<super::ArtifactInfo>, String> {
    use super::{ArtifactKind, ArtifactRerunKind};
    let mut outputs = Vec::new();
    for artifact in store.desktop_dub_outputs(paths, item_id)? {
        let variant = (!artifact.variant_key.is_empty()).then_some(artifact.variant_key);
        let mut push = |id: &str, title: &str, group: &str, kind: ArtifactKind, job_type: &str,
                        rerun_kind: ArtifactRerunKind, path: String, container, backend| {
            let meta = super::load_artifact_voice_clone_meta(&kind, Path::new(&path));
            let (id, title) = match &variant {
                Some(label) => (format!("{id}_variant_{label}"), format!("{title} ({label})")),
                None => (id.into(), title.into()),
            };
            outputs.push(super::ArtifactInfo {
                id, title, path, exists: true, group: group.into(), kind,
                job_type: Some(job_type.into()), variant_label: variant.clone(),
                track_id: artifact.source_track_id.clone(), mux_container: container,
                tts_backend_id: backend, rerun_kind: Some(rerun_kind),
                voice_clone_outcome: meta.as_ref().and_then(|meta| meta.voice_clone_outcome.clone()),
                voice_clone_requested_segments: meta.as_ref().and_then(|meta| meta.voice_clone_requested_segments),
                voice_clone_converted_segments: meta.as_ref().and_then(|meta| meta.voice_clone_converted_segments),
                voice_clone_fallback_segments: meta.as_ref().and_then(|meta| meta.voice_clone_fallback_segments),
                voice_clone_standard_tts_segments: meta.and_then(|meta| meta.voice_clone_standard_tts_segments),
            });
        };
        match artifact.kind.as_str() {
            "render" => match artifact.backend.clone().as_deref() {
                Some("cosyvoice") => push(
                    "tts_cosyvoice_manifest", "TTS manifest (CosyVoice 2)", "TTS", ArtifactKind::TtsManifest,
                    "dub_voice_preserving_v1", ArtifactRerunKind::DubVoicePreservingV1, artifact.path, None, artifact.backend,
                ),
                // A render of an experimental backend is its own output with its own rerun; it is
                // never listed or rerun as the managed dub (the SQLite desktop kept the two apart
                // by skipping the folders `"pyttsx3_v1" | "tts_neural_local_v1" | "dub_voice_preserving_v1" | "cosyvoice"`).
                Some(backend) if !matches!(backend, "openvoice_v2" | "pyttsx3_v1" | "tts_neural_local_v1") => push(
                    &format!("tts_manifest_backend_{backend}"), &format!("TTS manifest ({backend})"), "TTS experiments",
                    ArtifactKind::TtsManifest, "experimental_voice_backend_render_v1",
                    ArtifactRerunKind::ExperimentalVoiceBackendRenderV1, artifact.path, None, artifact.backend,
                ),
                _ => push(
                    "tts_voice_preserving_manifest", "TTS manifest (voice-preserving)", "TTS", ArtifactKind::TtsManifest,
                    "dub_voice_preserving_v1", ArtifactRerunKind::DubVoicePreservingV1, artifact.path, None, artifact.backend,
                ),
            },
            "background" => {
                let (prefix, backend, job_type, rerun) = match artifact.backend.as_deref() {
                    Some("demucs") => ("sep_demucs", "Demucs", "separate_audio_demucs_v1", ArtifactRerunKind::SeparateDemucs),
                    Some("spleeter") => ("sep_spleeter", "Spleeter", "separate_audio_spleeter", ArtifactRerunKind::SeparateSpleeter),
                    _ => continue,
                };
                push(&format!("{prefix}_background"), &format!("Background ({backend})"),
                     "Separation", ArtifactKind::SeparationStem, job_type, rerun.clone(), artifact.path, None, None);
                if let Some(vocals) = artifact.files.into_iter().find(|file| file.kind == "vocals_stem") {
                    push(&format!("{prefix}_vocals"), &format!("Vocals ({backend})"),
                         "Separation", ArtifactKind::SeparationStem, job_type, rerun, vocals.path, None, None);
                }
            }
            "mix" => {
                push("dub_mix", "Mix dub preview (WAV)", "Dub preview", ArtifactKind::DubMix,
                     "mix_dub_preview_v1", ArtifactRerunKind::MixDubPreviewV1, artifact.path, None, None);
                if let Some(speech) = artifact.files.into_iter().find(|file| file.kind == "speech_stem") {
                    push("dub_speech_stem", "Speech stem (WAV)", "Dub preview", ArtifactKind::DubSpeechStem,
                         "mix_dub_preview_v1", ArtifactRerunKind::MixDubPreviewV1, speech.path, None, None);
                }
            }
            "mux" => push("dub_mux_mkv", "Mux dub preview (MKV)", "Dub preview", ArtifactKind::DubMux,
                          "mux_dub_preview_v1", ArtifactRerunKind::MuxDubPreviewV1, artifact.path, Some("mkv".into()), None),
            "export_pack" => push("export_pack", "Export pack (ZIP)", "Exports", ArtifactKind::ExportPack,
                                  "export_pack_v1", ArtifactRerunKind::ExportPackV1, artifact.path, None, None),
            "qc" => {
                let Some(track_id) = artifact.source_track_id.as_deref() else { continue; };
                let filename = match variant.as_deref() {
                    Some(label) => format!("qc_report_v1_{track_id}_{label}.json"),
                    None => format!("qc_report_v1_{track_id}.json"),
                };
                outputs.push(super::ArtifactInfo {
                    id: format!("qc_{filename}"), title: format!("QC report ({filename})"),
                    path: artifact.path, exists: true, group: "QC".into(),
                    kind: ArtifactKind::QcReport, job_type: Some("qc_report_v1".into()),
                    variant_label: variant, track_id: Some(track_id.to_owned()),
                    mux_container: None, tts_backend_id: artifact.backend, rerun_kind: None,
                    voice_clone_outcome: None, voice_clone_requested_segments: None,
                    voice_clone_converted_segments: None, voice_clone_fallback_segments: None,
                    voice_clone_standard_tts_segments: None,
                });
            }
            _ => {}
        }
    }
    Ok(outputs)
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_artifacts_list_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>,
) -> Result<Vec<super::ArtifactInfo>, String> {
    let id = item_id.or(itemId).filter(|id| !id.trim().is_empty()).ok_or("missing required key itemId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| copied_dub_artifacts(store, &paths, id.trim())).await
}

fn copied_qc_report(
    store: &SurrealTrial, paths: &AppPaths, item_id: &str, track_id: &str, variant_label: Option<&str>,
) -> Result<Option<serde_json::Value>, String> {
    let variant = super::normalize_variant_label(variant_label).unwrap_or_default();
    let artifact = store.desktop_dub_outputs(paths, item_id)?.into_iter().find(|artifact| {
        artifact.kind == "qc" && artifact.variant_key == variant
            && artifact.source_track_id.as_deref() == Some(track_id)
    });
    artifact.map(|artifact| {
        let bytes = std::fs::read(artifact.path).map_err(|error| error.to_string())?;
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())
    }).transpose()
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_qc_report_v1_load(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, track_id: Option<String>, trackId: Option<String>,
    variant_label: Option<String>, variantLabel: Option<String>,
) -> Result<Option<serde_json::Value>, String> {
    let id = item_id.or(itemId).filter(|id| !id.trim().is_empty()).ok_or("missing required key itemId")?;
    let track = track_id.or(trackId).filter(|id| !id.trim().is_empty()).ok_or("missing required key trackId")?;
    let variant = variant_label.or(variantLabel);
    let paths = paths.inner().clone();
    query_store(state, move |store| copied_qc_report(store, &paths, id.trim(), track.trim(), variant.as_deref())).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn media_asset_allow(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: Option<String>, itemId: Option<String>, path: String,
) -> Result<String, String> {
    use voxvulgi_engine::surreal_desktop_localization::localization_profile_file;
    let id = item_id.or(itemId).filter(|id| !id.trim().is_empty()).ok_or("missing required key itemId")?;
    let startup = *app.state::<Startup>().inner();
    let paths = paths.inner().clone();
    let canonical = query_store(state, move |store| {
        let item = store.desktop_get_library_item(id.trim())?;
        if startup == Startup::Installed {
            return super::validate_media_asset_candidate(&paths, id.trim(), &item.media_path, &path);
        }
        // A hidden installed proof may read one explicit fixture alongside its profile.
        // Other external paths can still point at the original library.
        if startup == Startup::InstalledProof {
            let fixture = paths.base_dir.with_extension("preview.png");
            if Path::new(&path) == fixture && Path::new(&item.media_path) == fixture {
                let metadata = std::fs::symlink_metadata(&fixture).map_err(|error| error.to_string())?;
                if !metadata.is_file() || redirected(&metadata) || fixture.canonicalize().ok().as_ref() != Some(&fixture) {
                    return Err("Installed-profile preview fixture must be an ordinary file".into());
                }
                return super::validate_media_asset_candidate(&paths, id.trim(), &item.media_path, &path);
            }
        }
        let candidate = localization_profile_file(&paths, &path)?;
        let source = localization_profile_file(&paths, &item.media_path).unwrap_or_default();
        super::validate_media_asset_candidate(
            &paths, id.trim(), &source.to_string_lossy(), &candidate.to_string_lossy(),
        )
    }).await?;
    app.asset_protocol_scope().allow_file(&canonical).map_err(|error| error.to_string())?;
    Ok(canonical.to_string_lossy().into_owned())
}

#[tauri::command]
async fn jobs_enqueue_import_local(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle, path: String,
    add_to_localization_workspace: Option<bool>, apply_batch_on_import: Option<bool>,
) -> Result<jobs::JobRow, String> {
    let paths = paths.inner().clone();
    let job = query_store(state, move |store| store.desktop_import_local_file(
        &paths, &path, add_to_localization_workspace.unwrap_or(false), apply_batch_on_import.unwrap_or(true),
    )).await?;
    // Batch-on-import may have queued follow-up stages; without workers they stay queued.
    if let Some(queue) = app.try_state::<DesktopQueue>() {
        queue.workers.wake();
    }
    Ok(job)
}

#[tauri::command]
async fn jobs_enqueue_asr_local(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: String, lang: Option<String>,
) -> Result<jobs::JobRow, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let job = query_store(state, move |store| store.desktop_enqueue_asr(&paths, item_id, lang)).await?;
    queue.workers.wake();
    Ok(job)
}

#[tauri::command]
async fn jobs_enqueue_translate_local(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: String, source_track_id: String,
) -> Result<jobs::JobRow, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let job = query_store(state, move |store| {
        store.desktop_enqueue_translation(&paths, item_id, source_track_id)
    }).await?;
    queue.workers.wake();
    Ok(job)
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_enqueue_diarize_local_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: Option<String>, itemId: Option<String>,
    source_track_id: Option<String>, sourceTrackId: Option<String>,
    backend: Option<String>, speaker_count: Option<jobs::DiarizationSpeakerCountRequest>,
    speakerCount: Option<jobs::DiarizationSpeakerCountRequest>,
) -> Result<jobs::JobRow, String> {
    let item_id = item_id.or(itemId).map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty()).ok_or("missing required key itemId")?;
    let source_track_id = source_track_id.or(sourceTrackId).map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty()).ok_or("missing required key sourceTrackId")?;
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let job = query_store(state, move |store| store.desktop_enqueue_diarization(
        &paths, item_id, source_track_id, backend, speaker_count.or(speakerCount),
    )).await?;
    queue.workers.wake();
    Ok(job)
}

async fn enqueue_localization<T: Send + 'static>(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle,
    enqueue: impl FnOnce(&SurrealTrial) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let result = query_store(state, enqueue).await?;
    queue.workers.wake();
    Ok(result)
}

#[tauri::command]
async fn jobs_enqueue_localization_run_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    request: jobs::LocalizationRunRequest,
) -> Result<jobs::LocalizationRunQueueSummary, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| store.desktop_start_localization_run(&paths, request)).await
}

#[tauri::command]
async fn jobs_enqueue_dub_voice_preserving_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: String, source_track_id: String,
) -> Result<jobs::JobRow, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| store.desktop_enqueue_dub_standalone(&paths, item_id, source_track_id)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_enqueue_mix_dub_preview_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: Option<String>, itemId: Option<String>, ducking_strength: Option<f32>, duckingStrength: Option<f32>,
    loudness_target_lufs: Option<f32>, loudnessTargetLufs: Option<f32>,
    timing_fit_enabled: Option<bool>, timingFitEnabled: Option<bool>,
    timing_fit_min_factor: Option<f32>, timingFitMinFactor: Option<f32>,
    timing_fit_max_factor: Option<f32>, timingFitMaxFactor: Option<f32>,
) -> Result<jobs::JobRow, String> {
    let item = item_id.or(itemId).ok_or("missing required key itemId")?;
    let paths = paths.inner().clone();
    let options = DesktopDubMixOptions {
        ducking_strength:ducking_strength.or(duckingStrength), loudness_target_lufs:loudness_target_lufs.or(loudnessTargetLufs),
        timing_fit_enabled:timing_fit_enabled.or(timingFitEnabled), timing_fit_min_factor:timing_fit_min_factor.or(timingFitMinFactor),
        timing_fit_max_factor:timing_fit_max_factor.or(timingFitMaxFactor),
    };
    enqueue_localization(state, app, move |store| store.desktop_enqueue_mix_standalone(&paths, item, options)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_enqueue_mux_dub_preview_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: Option<String>, itemId: Option<String>, output_container: Option<String>, outputContainer: Option<String>,
    keep_original_audio: Option<bool>, keepOriginalAudio: Option<bool>,
    dubbed_audio_lang: Option<String>, dubbedAudioLang: Option<String>,
    original_audio_lang: Option<String>, originalAudioLang: Option<String>,
) -> Result<jobs::JobRow, String> {
    let item = item_id.or(itemId).ok_or("missing required key itemId")?;
    let paths = paths.inner().clone();
    let options = DesktopDubMuxOptions {
        output_container:output_container.or(outputContainer), keep_original_audio:keep_original_audio.or(keepOriginalAudio),
        dubbed_audio_lang:dubbed_audio_lang.or(dubbedAudioLang), original_audio_lang:original_audio_lang.or(originalAudioLang),
    };
    enqueue_localization(state, app, move |store| store.desktop_enqueue_mux_standalone(&paths, item, options)).await
}

#[tauri::command]
async fn jobs_enqueue_separate_audio_spleeter(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle, item_id: String,
) -> Result<jobs::JobRow, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| store.desktop_enqueue_separation_standalone(&paths, item_id, "spleeter")).await
}

#[tauri::command]
async fn jobs_enqueue_separate_audio_demucs_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle, item_id: String,
) -> Result<jobs::JobRow, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| store.desktop_enqueue_separation_standalone(&paths, item_id, "demucs")).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_enqueue_qc_report_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: String, track_id: String, variant_label: Option<String>, variantLabel: Option<String>,
) -> Result<jobs::JobRow, String> {
    let paths = paths.inner().clone();
    let variant = variant_label.or(variantLabel);
    enqueue_localization(state, app, move |store| {
        store.desktop_enqueue_localization_qc_standalone(&paths, item_id, track_id, variant)
    }).await
}

#[tauri::command]
async fn jobs_enqueue_export_pack_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: String,
) -> Result<jobs::JobRow, String> {
    let paths = paths.inner().clone();
    enqueue_localization(state, app, move |store| {
        store.desktop_enqueue_localization_export_pack_standalone(&paths, item_id)
    }).await
}

#[tauri::command]
async fn tools_tts_neural_local_v1_status(paths: State<'_, AppPaths>) -> Result<voxvulgi_engine::tools::TtsNeuralLocalV1PackStatus, String> {
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::tools::tts_neural_local_v1_pack_status(&paths))
        .await.map_err(|error| error.to_string())
}

#[tauri::command]
async fn tools_tts_voice_preserving_local_v1_status(paths: State<'_, AppPaths>) -> Result<voxvulgi_engine::tools::TtsVoicePreservingLocalV1PackStatus, String> {
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::tools::tts_voice_preserving_local_v1_pack_status(&paths))
        .await.map_err(|error| error.to_string())
}

#[tauri::command]
async fn translation_style_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String,
) -> Result<Option<voxvulgi_engine::translate::TranslationStyleSettings>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_translation_style_get(&paths, &item_id)).await
}

#[tauri::command]
async fn translation_style_set(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String,
    settings: voxvulgi_engine::translate::TranslationStyleSettings,
) -> Result<voxvulgi_engine::translate::TranslationStyleSettings, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_translation_style_set(&paths, &item_id, settings)).await
}

#[tauri::command]
async fn glossary_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: Option<String>,
) -> Result<voxvulgi_engine::translate::GlossaryBundle, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_translation_glossary_get(&paths, item_id.as_deref())).await
}

#[tauri::command]
async fn subtitles_list_tracks(
    state: State<'_, Arc<SurrealTrial>>, item_id: String,
) -> Result<Vec<subtitle_tracks::SubtitleTrackRow>, String> {
    query_store(state, move |store| store.desktop_localization_tracks(&item_id)).await
}

#[tauri::command]
async fn subtitles_load_track(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, track_id: String,
) -> Result<voxvulgi_engine::subtitles::SubtitleDocument, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_localization_load_track(&paths, &track_id)).await
}

#[tauri::command]
async fn subtitles_save_new_version(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, track_id: String,
    doc: voxvulgi_engine::subtitles::SubtitleDocument,
) -> Result<subtitle_tracks::SubtitleTrackRow, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_localization_save_track(&paths, &track_id, doc)).await
}

#[tauri::command]
async fn subtitles_export_doc_srt(
    paths: State<'_, AppPaths>, doc: voxvulgi_engine::subtitles::SubtitleDocument, out_path: String,
) -> Result<(), String> {
    export_subtitle(paths, doc, out_path, voxvulgi_engine::surreal_desktop_export::SubtitleExportFormat::Srt).await
}

#[tauri::command]
async fn subtitles_export_doc_vtt(
    paths: State<'_, AppPaths>, doc: voxvulgi_engine::subtitles::SubtitleDocument, out_path: String,
) -> Result<(), String> {
    export_subtitle(paths, doc, out_path, voxvulgi_engine::surreal_desktop_export::SubtitleExportFormat::Vtt).await
}

async fn export_subtitle(
    paths: State<'_, AppPaths>,
    doc: voxvulgi_engine::subtitles::SubtitleDocument,
    out_path: String,
    format: voxvulgi_engine::surreal_desktop_export::SubtitleExportFormat,
) -> Result<(), String> {
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        voxvulgi_engine::surreal_desktop_export::export_subtitle_document(&paths, &doc, &out_path, format)
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_export_source_media(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, out_path: Option<String>, outPath: Option<String>,
) -> Result<super::ExportedFile, String> {
    let (item_id, out_path) = export_arguments(item_id.or(itemId), out_path.or(outPath))?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        let file_bytes = store.desktop_export_source_mkv(&paths, &item_id, &out_path)?;
        Ok(super::ExportedFile { out_path, file_bytes })
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_export_mux_preview_mp4(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, out_path: Option<String>, outPath: Option<String>,
) -> Result<super::ExportedFile, String> {
    let (item_id, out_path) = export_arguments(item_id.or(itemId), out_path.or(outPath))?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        let file_bytes = store.desktop_export_preview_mkv(&paths, &item_id, &out_path)?;
        Ok(super::ExportedFile { out_path, file_bytes })
    }).await
}

fn export_arguments(item_id: Option<String>, out_path: Option<String>) -> Result<(String, String), String> {
    let item_id = item_id.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
        .ok_or("missing required key itemId")?;
    let out_path = out_path.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
        .ok_or("missing required key outPath")?;
    Ok((item_id, out_path))
}

#[tauri::command]
async fn speakers_list(
    state: State<'_, Arc<SurrealTrial>>, item_id: String,
) -> Result<Vec<speakers::ItemSpeakerSetting>, String> {
    query_store(state, move |store| store.desktop_localization_speakers(&item_id)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn speakers_upsert(
    state: State<'_, Arc<SurrealTrial>>, item_id: String, speaker_key: String,
    display_name: Option<String>, voice_profile_id: Option<String>, tts_voice_id: Option<String>,
    tts_voice_profile_path: Option<String>, tts_voice_profile_paths: Option<Vec<String>>,
    style_preset: Option<String>, prosody_preset: Option<String>, pronunciation_overrides: Option<String>,
    render_mode: Option<String>, subtitle_prosody_mode: Option<String>,
) -> Result<speakers::ItemSpeakerSetting, String> {
    let update = DesktopSpeakerUpdate {
        display_name, voice_profile_id, tts_voice_id, tts_voice_profile_path, tts_voice_profile_paths,
        style_preset, prosody_preset, pronunciation_overrides, render_mode, subtitle_prosody_mode,
    };
    query_store(state, move |store| store.desktop_localization_speaker_upsert(&item_id, &speaker_key, update)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_get(
    state: State<'_, Arc<SurrealTrial>>, item_id: Option<String>, itemId: Option<String>,
) -> Result<Option<voice_plans::ItemVoicePlan>, String> {
    let id = item_id.or(itemId).map(|id| id.trim().to_owned()).filter(|id| !id.is_empty())
        .ok_or("missing required key itemId")?;
    query_store(state, move |store| store.desktop_localization_voice_plan(&id)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_upsert(
    state: State<'_, Arc<SurrealTrial>>, item_id: Option<String>, itemId: Option<String>,
    plan: voice_plans::ItemVoicePlanUpsert,
) -> Result<voice_plans::ItemVoicePlan, String> {
    let id = item_id.or(itemId).map(|id| id.trim().to_owned()).filter(|id| !id.is_empty())
        .ok_or("missing required key itemId")?;
    query_store(state, move |store| store.desktop_localization_voice_plan_upsert(&id, plan)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_delete(
    state: State<'_, Arc<SurrealTrial>>, item_id: Option<String>, itemId: Option<String>,
) -> Result<(), String> {
    let id = item_id.or(itemId).map(|id| id.trim().to_owned()).filter(|id| !id.is_empty())
        .ok_or("missing required key itemId")?;
    query_store(state, move |store| store.desktop_localization_voice_plan_delete(&id)).await
}

#[tauri::command]
async fn voice_library_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, kind: Option<String>,
) -> Result<Vec<voice_library::VoiceLibraryProfile>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_library_list(&paths, kind.as_deref())).await
}

#[tauri::command]
async fn voice_library_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, profile_id: String,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_library_get(&paths, &profile_id)).await
}

#[tauri::command]
async fn voice_templates_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<voxvulgi_engine::voice_templates::VoiceTemplate>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_templates_list(&paths)).await
}

#[tauri::command]
async fn voice_templates_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_templates_get(&paths, &template_id)).await
}

#[tauri::command]
async fn voice_cast_packs_list(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<Vec<voxvulgi_engine::voice_cast_packs::VoiceCastPack>, String> {
    query_store(state, SurrealTrial::desktop_voice_cast_packs_list).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn library_get_many(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_ids: Option<Vec<String>>, itemIds: Option<Vec<String>>,
) -> Result<Vec<library::LibraryItem>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_get_many");
    let ids = library_ids(item_ids.or(itemIds).unwrap_or_default());
    let store = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || store.desktop_get_library_items(&ids))
        .await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn library_query(
    state: State<'_, Arc<SurrealTrial>>,
    limit: usize,
    offset: usize,
    file_status: Option<String>,
    query: Option<String>,
    media_type: Option<String>,
    source: Option<String>,
    single_video_only: Option<bool>,
    sort_by: Option<String>,
    direction: Option<String>,
    favorite_item_ids: Option<Vec<String>>,
    source_subscription_id: Option<String>,
    loose_videos_only: Option<bool>,
    paths: State<'_, AppPaths>,
    request_id: Option<String>,
    span_id: Option<String>,
) -> Result<library::LibraryPage, String> {
    let timer = super::InvokeTimer::start_with_context(paths.inner().clone(), "library_query", request_id, span_id);
    let options = library::LibraryQueryOptions {
        file_status,
        query,
        media_type,
        source,
        single_video_only: single_video_only.unwrap_or(false),
        sort_by,
        direction,
        favorite_item_ids,
        source_subscription_id,
        loose_videos_only: loose_videos_only.unwrap_or(false),
        ..Default::default()
    };
    let paths = paths.inner().clone();
    measured_store(&timer, state, "store_request", move |store| {
        store.desktop_query_library_items_with_paths(limit, offset, &options, Some(&paths))
    }).await
}

#[tauri::command]
async fn safe_mode_status(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle, paths: State<'_, AppPaths>,
) -> Result<super::SafeModeStatus, String> {
    let stopped = app.try_state::<DesktopQueue>().is_none();
    let shared = app.try_state::<super::AppState>();
    let enabled = stopped || shared.as_ref().is_some_and(|shared| {
        shared.safe_mode_enabled.load(std::sync::atomic::Ordering::SeqCst)
    });
    let persisted_enabled = config::load_safe_mode_config(&paths).is_ok_and(|settings| settings.enabled);
    let cli_enabled = shared.is_some_and(|shared| shared.safe_mode_cli);
    let queue_paused = stopped || query_store(state, SurrealTrial::desktop_queue_control).await?.paused;
    Ok(super::SafeModeStatus { enabled, persisted_enabled, cli_enabled, queue_paused })
}

#[tauri::command]
async fn library_download_preflight(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, urls: Vec<String>,
    request_id: Option<String>, span_id: Option<String>,
) -> Result<Vec<library::DownloadPreflightRow>, String> {
    let paths = paths.inner().clone();
    let timer = super::InvokeTimer::start_with_context(paths.clone(), "library_download_preflight", request_id, span_id);
    // Store reads plus, for a path without a current stored observation, the bounded storage probe.
    measured_store(&timer, state, "store_and_storage_observation", move |store| {
        store.desktop_download_preflight(&paths, &urls)
    }).await
}

#[tauri::command]
async fn video_libraries_list(state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>) -> Result<Vec<VideoLibraryRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "video_libraries_list");
    query_store(state, SurrealTrial::desktop_video_libraries).await
}

#[tauri::command]
fn download_presets_get(paths: State<'_, AppPaths>) -> Result<config::DownloadPresetsConfig, String> {
    config::load_download_presets_config(&paths).map_err(|error| error.to_string())
}

#[tauri::command]
fn provider_transfer_settings_get(paths: State<'_, AppPaths>) -> Result<config::ProviderTransferSettings, String> {
    config::load_provider_transfer_settings(&paths).map_err(|error| error.to_string())
}

#[tauri::command]
fn provider_transfer_settings_set(
    paths: State<'_, AppPaths>, settings: config::ProviderTransferSettings,
) -> Result<config::ProviderTransferSettings, String> {
    config::save_provider_transfer_settings(&paths, &settings).map_err(|error| error.to_string())
}

#[tauri::command]
async fn tools_ytdlp_status(
    paths: State<'_, AppPaths>, force: Option<bool>,
) -> Result<voxvulgi_engine::tools::YtDlpToolsStatus, String> {
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if force.unwrap_or(false) { voxvulgi_engine::tools::ytdlp_tools_status_forced(&paths) }
        else { voxvulgi_engine::tools::ytdlp_tools_status(&paths) }
    }).await.map_err(|error| error.to_string())
}

#[tauri::command]
async fn tools_instagram_profile_provider_status(
    paths: State<'_, AppPaths>,
) -> Result<voxvulgi_engine::tools::InstagramProfileProviderStatus, String> {
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || voxvulgi_engine::tools::instagram_profile_provider_status(&paths))
        .await.map_err(|error| error.to_string())
}

#[tauri::command]
fn localization_pipeline_presets_get(
    paths: State<'_, AppPaths>,
) -> Result<config::LocalizationPipelinePresetCatalog, String> {
    config::load_localization_pipeline_presets(&paths).map_err(|error| error.to_string())
}

#[tauri::command]
fn localization_pipeline_presets_save(
    paths: State<'_, AppPaths>, preset: config::LocalizationPipelinePreset,
) -> Result<config::LocalizationPipelinePresetCatalog, String> {
    config::save_localization_pipeline_preset(&paths, preset).map_err(|error| error.to_string())
}

#[tauri::command]
fn localization_pipeline_presets_delete(
    paths: State<'_, AppPaths>, preset_id: String,
) -> Result<config::LocalizationPipelinePresetCatalog, String> {
    config::delete_localization_pipeline_preset(&paths, &preset_id).map_err(|error| error.to_string())
}

#[tauri::command]
fn config_batch_on_import_get(paths: State<'_, AppPaths>) -> Result<config::BatchOnImportRules, String> {
    config::load_batch_on_import_rules(&paths).map_err(|error| error.to_string())
}

#[tauri::command]
async fn youtube_subscription_overview(
    state: State<'_, Arc<SurrealTrial>>, include_library: bool,
) -> Result<serde_json::Value, String> {
    query_store(state, move |store| store.desktop_youtube_subscription_overview(include_library)).await
}

#[tauri::command]
async fn youtube_subscriptions_update_source(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String, title: String,
    source_url: String, expected_source_url: String, expected_title: String, confirm_same_source: bool,
) -> Result<subscriptions::YoutubeSubscriptionRow, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_update_youtube_source(
        &paths, &id, &title, &source_url, &expected_source_url, &expected_title, confirm_same_source,
    )).await
}

#[tauri::command]
async fn youtube_subscriptions_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<voxvulgi_engine::subscriptions::YoutubeSubscriptionRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "youtube_subscriptions_list");
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_youtube_subscriptions(&paths)).await
}

#[tauri::command]
async fn youtube_subscriptions_find_known_source(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, source_url: String,
) -> Result<Option<subscriptions::YoutubeSubscriptionRow>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_find_known_youtube_subscription(&paths, &source_url)).await
}

#[tauri::command]
async fn youtube_subscriptions_subscribe(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    subscription: subscriptions::YoutubeSubscriptionUpsert,
) -> Result<subscriptions::YoutubeSubscriptionSubscribeResult, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_save_youtube_subscription(&paths, subscription, true)).await
}

#[tauri::command]
async fn youtube_subscriptions_upsert(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    subscription: subscriptions::YoutubeSubscriptionUpsert,
) -> Result<subscriptions::YoutubeSubscriptionRow, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_save_youtube_subscription(&paths, subscription, false)
        .map(|saved| saved.subscription)).await
}

#[tauri::command]
async fn youtube_subscriptions_set_library(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String, library_id: Option<String>,
) -> Result<subscriptions::YoutubeSubscriptionRow, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_set_youtube_subscription_library(&paths, &id, library_id.as_deref())).await
}

#[tauri::command]
async fn youtube_subscriptions_set_manual_status(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String, status: String,
) -> Result<subscriptions::YoutubeSubscriptionStatusChangeReceipt, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_set_youtube_subscription_status(
        &paths, &id, &status, subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR,
    )).await
}

#[tauri::command]
async fn youtube_subscriptions_delete(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<(), String> {
    youtube_subscriptions_set_manual_status(state, paths, id, "deleted".into()).await.map(|_| ())
}

#[tauri::command]
async fn youtube_subscriptions_output_dir(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<String, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_youtube_subscription_output(&paths, &id)
        .map(|path| path.to_string_lossy().into_owned())).await
}

#[tauri::command]
async fn youtube_subscriptions_preview_output_dir(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    request: subscriptions::YoutubeSubscriptionOutputPreviewRequest,
) -> Result<subscriptions::YoutubeSubscriptionOutputPreview, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_preview_youtube_subscription_output(&paths, request)).await
}

#[tauri::command]
async fn youtube_subscriptions_archive_stats(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    request_id: Option<String>, span_id: Option<String>,
) -> Result<std::collections::HashMap<String, usize>, String> {
    let timer = super::InvokeTimer::start_with_context(
        paths.inner().clone(), "youtube_subscriptions_archive_stats", request_id, span_id,
    );
    measured_store(&timer, state, "store_request", SurrealTrial::desktop_youtube_archive_stats).await
}

#[tauri::command]
async fn youtube_subscription_groups_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<voxvulgi_engine::subscriptions::YoutubeSubscriptionGroupRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "youtube_subscription_groups_list");
    query_store(state, SurrealTrial::desktop_youtube_subscription_groups).await
}

#[tauri::command]
async fn youtube_subscription_groups_upsert(
    state: State<'_, Arc<SurrealTrial>>, group: subscriptions::YoutubeSubscriptionGroupUpsert,
) -> Result<subscriptions::YoutubeSubscriptionGroupRow, String> {
    query_store(state, move |store| store.desktop_save_youtube_group(group)).await
}

#[tauri::command]
async fn youtube_subscription_groups_delete(
    state: State<'_, Arc<SurrealTrial>>, id: String,
) -> Result<(), String> {
    query_store(state, move |store| store.desktop_delete_youtube_group(&id)).await
}

#[tauri::command]
async fn youtube_subscription_groups_set_for_subscription(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    subscription_id: String, group_ids: Vec<String>,
) -> Result<Vec<String>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_set_youtube_groups_for_subscription(&paths, &subscription_id, group_ids)).await
}

#[tauri::command]
async fn youtube_subscription_groups_clear_memberships(state: State<'_, Arc<SurrealTrial>>) -> Result<usize, String> {
    query_store(state, SurrealTrial::desktop_clear_youtube_group_memberships).await
}

#[tauri::command]
async fn youtube_subscriptions_activity(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<voxvulgi_engine::subscriptions::SubscriptionActivityRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "youtube_subscriptions_activity");
    query_store(state, SurrealTrial::desktop_youtube_subscriptions_activity).await
}

#[tauri::command]
async fn subscription_download_activity(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    request_id: Option<String>, span_id: Option<String>,
) -> Result<Vec<voxvulgi_engine::subscriptions::SubscriptionDownloadActivityRow>, String> {
    let timer = super::InvokeTimer::start_with_context(
        paths.inner().clone(), "subscription_download_activity", request_id, span_id,
    );
    measured_store(&timer, state, "store_request", SurrealTrial::desktop_subscription_download_activity).await
}

#[tauri::command]
async fn youtube_subscriptions_active_refresh_ids(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<String>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "youtube_subscriptions_active_refresh_ids");
    query_store(state, SurrealTrial::desktop_youtube_subscriptions_active_refresh_ids).await
}

#[tauri::command]
async fn instagram_subscriptions_list(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<voxvulgi_engine::instagram_subscriptions::InstagramSubscriptionRow>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_instagram_subscriptions(&paths)).await
}

#[tauri::command]
async fn instagram_subscriptions_upsert(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    subscription: instagram_subscriptions::InstagramSubscriptionUpsert,
) -> Result<instagram_subscriptions::InstagramSubscriptionRow, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_save_instagram_subscription(&paths, subscription, false)).await
}

#[tauri::command]
async fn instagram_subscriptions_subscribe(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    subscription: instagram_subscriptions::InstagramSubscriptionUpsert,
) -> Result<instagram_subscriptions::InstagramSubscriptionRow, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_save_instagram_subscription(&paths, subscription, true)).await
}

#[tauri::command]
async fn instagram_subscriptions_output_dir(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<String, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_instagram_subscription_output(&paths, &id)
        .map(|path| path.to_string_lossy().into_owned())).await
}

#[tauri::command]
async fn tiktok_subscriptions_list(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<Vec<voxvulgi_engine::tiktok_subscriptions::TiktokSubscriptionRow>, String> {
    query_store(state, SurrealTrial::desktop_tiktok_subscriptions).await
}

#[tauri::command]
async fn tiktok_subscriptions_upsert(
    state: State<'_, Arc<SurrealTrial>>, subscription: tiktok_subscriptions::TiktokSubscriptionUpsert,
) -> Result<tiktok_subscriptions::TiktokSubscriptionRow, String> {
    query_store(state, move |store| store.desktop_save_tiktok_subscription(subscription, false)).await
}

#[tauri::command]
async fn tiktok_subscriptions_subscribe(
    state: State<'_, Arc<SurrealTrial>>, subscription: tiktok_subscriptions::TiktokSubscriptionUpsert,
) -> Result<tiktok_subscriptions::TiktokSubscriptionRow, String> {
    query_store(state, move |store| store.desktop_save_tiktok_subscription(subscription, true)).await
}

#[tauri::command]
async fn image_subscriptions_list(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<Vec<voxvulgi_engine::image_subscriptions::ImageSubscriptionRow>, String> {
    query_store(state, SurrealTrial::desktop_image_subscriptions).await
}

#[tauri::command]
async fn image_subscriptions_upsert(
    state: State<'_, Arc<SurrealTrial>>,
    subscription: voxvulgi_engine::image_subscriptions::ImageSubscriptionUpsert,
) -> Result<voxvulgi_engine::image_subscriptions::ImageSubscriptionRow, String> {
    query_store(state, move |store| store.desktop_upsert_image_subscription(subscription)).await
}

#[tauri::command]
async fn image_subscriptions_archive(state: State<'_, Arc<SurrealTrial>>, id: String) -> Result<(), String> {
    query_store(state, move |store| store.desktop_archive_image_subscription(&id)).await
}

#[tauri::command]
async fn image_subscriptions_queue_one(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    // The installed profile also checks subscriptions with a saved destination, as SQLite does.
    let store = Arc::clone(&state);
    queue_command(app, move |workers| workers.enqueue_installed_image_subscription(&store, &id)).await
}

#[tauri::command]
async fn image_subscriptions_queue_due(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>,
) -> Result<Vec<jobs::JobRow>, String> {
    let store = Arc::clone(&state);
    queue_command(app, move |workers| workers.enqueue_due_installed_image_subscriptions(&store)).await
}

fn queue_provider_subscription(
    store: &SurrealTrial, paths: &AppPaths, service: &str, id: &str,
) -> Result<Vec<jobs::JobRow>, String> {
    let auth = provider_uses_saved_session(store, paths, service)?;
    store.desktop_enqueue_provider_subscription(paths, service, id, auth)
}

fn provider_uses_saved_session(store: &SurrealTrial, paths: &AppPaths, service: &str) -> Result<bool, String> {
    match service {
        "instagram" => store.desktop_instagram_auth_revision(paths)
            .map(|status| status.manual_cookie_configured).map_err(auth_error),
        "tiktok" => store.desktop_tiktok_auth_status(paths)
            .map(|status| status.configured).map_err(auth_error),
        _ => Ok(false),
    }
}

async fn queue_provider_subscription_command(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    service: &'static str, id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let jobs = query_store(state, move |store| queue_provider_subscription(store, &paths, service, &id)).await?;
    queue.workers.wake();
    Ok(jobs)
}

#[tauri::command]
async fn youtube_subscriptions_queue_one(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    queue_provider_subscription_command(app, state, paths, "youtube", id).await
}

#[tauri::command]
async fn instagram_subscriptions_queue_one(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    queue_provider_subscription_command(app, state, paths, "instagram", id).await
}

#[tauri::command]
async fn tiktok_subscriptions_queue_one(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    queue_provider_subscription_command(app, state, paths, "tiktok", id).await
}

async fn queue_provider_subscriptions_command(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    service: &'static str, force: bool, group_id: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let jobs = query_store(state, move |store| {
        queue_provider_subscriptions(store, &paths, service, force, group_id.as_deref())
    }).await?;
    queue.workers.wake();
    Ok(jobs)
}

fn queue_provider_subscriptions(
    store: &SurrealTrial, paths: &AppPaths, service: &str, force: bool, group_id: Option<&str>,
) -> Result<Vec<jobs::JobRow>, String> {
    if service == "youtube" && force {
        store.desktop_set_recurring_paused(false)?;
    }
    store.desktop_enqueue_provider_subscriptions(paths, service, force, group_id)
}

#[tauri::command]
async fn youtube_subscriptions_queue_all_active(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<(), String> {
    queue_provider_subscriptions_command(app, state, paths, "youtube", false, None).await.map(|_| ())
}

#[tauri::command]
async fn youtube_subscriptions_update_all(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<(), String> {
    queue_provider_subscriptions_command(app, state, paths, "youtube", true, None).await.map(|_| ())
}

#[tauri::command]
async fn youtube_subscriptions_queue_group(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, group_id: String,
) -> Result<Vec<jobs::JobRow>, String> {
    queue_provider_subscriptions_command(app, state, paths, "youtube", false, Some(group_id)).await
}

#[tauri::command]
async fn instagram_subscriptions_queue_all_active(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "instagram_subscriptions_queue_all_active");
    queue_provider_subscriptions_command(app, state, paths, "instagram", false, None).await
}

#[tauri::command]
async fn tiktok_subscriptions_queue_all_active(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<Vec<jobs::JobRow>, String> {
    queue_provider_subscriptions_command(app, state, paths, "tiktok", false, None).await
}

#[tauri::command]
async fn instagram_subscriptions_delete(state: State<'_, Arc<SurrealTrial>>, id: String) -> Result<(), String> {
    query_store(state, move |store| store.desktop_archive_instagram_subscription(&id)).await
}

#[tauri::command]
async fn tiktok_subscriptions_delete(state: State<'_, Arc<SurrealTrial>>, id: String) -> Result<(), String> {
    query_store(state, move |store| store.desktop_archive_tiktok_subscription(&id)).await
}

#[tauri::command]
fn downloads_dir_status(
    paths: State<'_, AppPaths>, startup: State<'_, Startup>,
) -> Result<super::DownloadDirStatus, String> {
    if *startup.inner() == Startup::Installed {
        // The installed desktop downloads to the saved destinations, as the SQLite desktop does.
        return super::build_download_dir_status(&paths);
    }
    Ok(copied_profile_downloads_dir_status(&paths))
}

fn copied_profile_downloads_dir_status(paths: &AppPaths) -> super::DownloadDirStatus {
    let root = paths.base_dir.join("worker_media");
    let exists = root.is_dir();
    let root = root.to_string_lossy().into_owned();
    let feature_roots = ["video", "instagram", "tiktok", "images", "localization"].into_iter()
        .map(|key| super::FeatureStorageRootStatus {
            key: key.into(), label: super::feature_root_label(key).into(),
            current_dir: root.clone(), default_dir: root.clone(),
            override_dir: None, exists, free_space_bytes: None,
        }).collect();
    super::DownloadDirStatus {
        host_download_dir: root.clone(), current_dir: root.clone(), default_dir: root,
        exists, using_default: true, free_space_bytes: None, feature_roots,
    }
}

async fn queue_command<T: Send + 'static>(
    app: tauri::AppHandle,
    work: impl FnOnce(&SurrealTrialWorkers) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
        work(&queue.workers)
    }).await.map_err(|error| error.to_string())?
}

/// A YouTube, Instagram or TikTok request signs in only with the session saved from the sign-in
/// window; a request that brings its own sign-in is refused.
fn refuse_request_sign_in(auth_cookie: Option<&str>) -> Result<(), String> {
    if auth_cookie.is_some_and(|value| !value.trim().is_empty()) {
        return Err("A sign-in for one request is not supported. Sign in from Options instead.".into());
    }
    Ok(())
}

fn validate_copy_download_options(auth_cookie: Option<&str>, output_dir: Option<String>) -> Result<(), String> {
    refuse_request_sign_in(auth_cookie)?;
    if output_dir.is_some_and(|value| !value.trim().is_empty()) {
        return Err("Copied downloads use the isolated output directory".into());
    }
    Ok(())
}

#[tauri::command]
async fn jobs_enqueue_download_batch(
    app: tauri::AppHandle, paths: State<'_, AppPaths>, startup: State<'_, Startup>, urls: Vec<String>,
    auth_cookie: Option<String>, output_dir: Option<String>, preset_id: Option<String>,
    approved_missing_item_ids: Option<Vec<String>>,
) -> Result<Vec<jobs::JobRow>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_enqueue_download_batch");
    let paths = paths.inner().clone();
    if *startup.inner() == Startup::Installed {
        // Same folder and preset settings as the SQLite desktop command.
        let request = installed_download_request(auth_cookie, output_dir, preset_id, approved_missing_item_ids);
        return queue_command(app, move |workers| workers.enqueue_installed_video_batch(&paths, urls, request)).await;
    }
    validate_copy_download_options(auth_cookie.as_deref(), output_dir)?;
    queue_command(app, move |workers| {
        validate_copy_preset_and_repairs(&paths, preset_id, approved_missing_item_ids)?;
        workers.enqueue_desktop_video_batch(urls)
    }).await
}

#[tauri::command]
async fn jobs_enqueue_selected_download_batch(
    app: tauri::AppHandle, paths: State<'_, AppPaths>, startup: State<'_, Startup>, urls: Vec<String>,
    auth_cookie: Option<String>, output_dir: Option<String>, preset_id: Option<String>,
    approved_missing_item_ids: Option<Vec<String>>, mode: String,
) -> Result<jobs::SelectedDownloadSubmissionReceipt, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_enqueue_selected_download_batch");
    let paths = paths.inner().clone();
    if *startup.inner() == Startup::Installed {
        let request = installed_download_request(auth_cookie, output_dir, preset_id, approved_missing_item_ids);
        return queue_command(app, move |workers| {
            workers.enqueue_installed_selected_videos(&paths, urls, &mode, request)
        }).await;
    }
    validate_copy_download_options(auth_cookie.as_deref(), output_dir)?;
    queue_command(app, move |workers| {
        validate_copy_preset_and_repairs(&paths, preset_id, approved_missing_item_ids)?;
        workers.enqueue_desktop_selected_videos(&paths, urls, &mode)
    }).await
}

fn installed_download_request(
    auth_cookie: Option<String>, output_dir: Option<String>, preset_id: Option<String>,
    approved_missing_item_ids: Option<Vec<String>>,
) -> voxvulgi_engine::surreal_trial_workers::InstalledDownloadRequest {
    voxvulgi_engine::surreal_trial_workers::InstalledDownloadRequest {
        auth_cookie, output_dir, preset_id,
        approved_missing_item_ids: approved_missing_item_ids.unwrap_or_default(),
    }
}

/// Instagram, TikTok and Image Archiver requests: the installed profile refuses what its workers
/// cannot honour with an installed-profile reason; copies keep their isolation refusals.
fn validate_provider_download_options(
    startup: Startup, lane: &str, auth_cookie: Option<&str>, output_dir: Option<String>,
) -> Result<(), String> {
    if startup == Startup::Installed {
        if lane != "images" {
            refuse_request_sign_in(auth_cookie)?;
        }
        return voxvulgi_engine::surreal_trial_workers::validate_installed_provider_request(
            lane, output_dir.as_deref(),
        );
    }
    validate_copy_download_options(auth_cookie, output_dir)
}

fn validate_copy_preset_and_repairs(
    paths: &AppPaths, preset_id: Option<String>, approved_missing_item_ids: Option<Vec<String>>,
) -> Result<(), String> {
    if approved_missing_item_ids.is_some_and(|ids| !ids.is_empty()) {
        return Err("Missing-file repair is unavailable in the migration copy".into());
    }
    if let Some(id) = preset_id {
        let config = config::load_download_presets_config(paths).map_err(|error| error.to_string())?;
        if config.default_preset_id.as_deref() != Some(id.as_str()) {
            return Err("The migration copy supports the default download preset".into());
        }
    }
    Ok(())
}

#[tauri::command]
async fn jobs_enqueue_instagram_batch(
    app: tauri::AppHandle, paths: State<'_, AppPaths>, state: State<'_, Arc<SurrealTrial>>,
    startup: State<'_, Startup>,
    urls: Vec<String>, auth_cookie: Option<String>, output_dir: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let (store, paths) = (Arc::clone(&state), paths.inner().clone());
    let installed = *startup.inner() == Startup::Installed;
    validate_provider_download_options(*startup.inner(), "instagram", auth_cookie.as_deref(), output_dir.clone())?;
    if installed {
        // Same folder setting as the SQLite desktop command.
        let request = voxvulgi_engine::surreal_parity_installed_sources::InstalledProviderRequest { output_dir };
        return queue_command(app, move |workers| {
            let auth = store.desktop_instagram_auth_revision(&paths).map_err(auth_error)?;
            workers.enqueue_installed_provider_batch(
                &store, &paths, "instagram", urls, auth.manual_cookie_configured, request,
            )
        }).await;
    }
    queue_command(app, move |workers| {
        let auth = store.desktop_instagram_auth_revision(&paths).map_err(auth_error)?;
        workers.enqueue_desktop_provider_batch("instagram", urls, auth.manual_cookie_configured)
    }).await
}

#[tauri::command]
async fn jobs_enqueue_tiktok_batch(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    startup: State<'_, Startup>,
    urls: Vec<String>, auth_cookie: Option<String>, output_dir: Option<String>,
) -> Result<Vec<jobs::JobRow>, String> {
    let (store, paths) = (Arc::clone(&state), paths.inner().clone());
    let installed = *startup.inner() == Startup::Installed;
    validate_provider_download_options(*startup.inner(), "tiktok", auth_cookie.as_deref(), output_dir.clone())?;
    if installed {
        // Same folder setting as the SQLite desktop command.
        let request = voxvulgi_engine::surreal_parity_installed_sources::InstalledProviderRequest { output_dir };
        return queue_command(app, move |workers| {
            let auth = provider_uses_saved_session(&store, &paths, "tiktok")?;
            workers.enqueue_installed_provider_batch(&store, &paths, "tiktok", urls, auth, request)
        }).await;
    }
    queue_command(app, move |workers| {
        let auth = provider_uses_saved_session(&store, &paths, "tiktok")?;
        workers.enqueue_desktop_provider_batch("tiktok", urls, auth)
    }).await
}

#[tauri::command]
async fn jobs_enqueue_image_batch(
    app: tauri::AppHandle, state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    startup: State<'_, Startup>, start_urls: Vec<String>, max_pages: Option<usize>,
    delay_ms: Option<u64>,
    allow_cross_domain: Option<bool>, follow_content_links: Option<bool>, skip_url_keywords: Option<Vec<String>>,
    output_subdir: Option<String>, output_dir: Option<String>, auth_cookie: Option<String>,
) -> Result<jobs::JobRow, String> {
    let installed = *startup.inner() == Startup::Installed;
    if !installed {
        validate_provider_download_options(*startup.inner(), "images", auth_cookie.as_deref(), output_dir.clone())?;
    }
    // SQLite saves a crawl with an explicit subfolder (Pinterest) below `images`.
    let explicit_subdir = output_subdir.as_deref().is_some_and(|subdir| !subdir.trim().is_empty());
    // The installed profile keeps the request's own cookie as the job's secret, as SQLite does.
    let request = image_batch::build_image_batch_request(
        start_urls, max_pages, delay_ms, allow_cross_domain, follow_content_links,
        skip_url_keywords.unwrap_or_default(), output_subdir, if installed { auth_cookie } else { None },
    ).map_err(|error| error.to_string())?;
    if installed {
        let (store, paths) = (Arc::clone(&state), paths.inner().clone());
        let options = voxvulgi_engine::surreal_parity_installed_sources::InstalledProviderRequest {
            output_dir, ..Default::default()
        };
        return queue_command(app, move |workers| {
            workers.enqueue_installed_image_request(&store, &paths, &request, explicit_subdir, options)
        }).await;
    }
    queue_command(app, move |workers| {
        let receipt = workers.enqueue_image_request(&request)?;
        workers.desktop_job(receipt["id"].as_str().ok_or("Missing image job ID")?)
    }).await
}

#[tauri::command]
async fn jobs_queue_control_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
) -> Result<jobs::JobQueueControlState, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_queue_control_get");
    if app.try_state::<DesktopQueue>().is_none() {
        return Ok(jobs::JobQueueControlState { paused: true });
    }
    query_store(state, SurrealTrial::desktop_queue_control).await
}

#[tauri::command]
async fn jobs_queue_control_set(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle, paused: bool,
) -> Result<jobs::JobQueueControlState, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "jobs_queue_control_set");
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let result = query_store(state, move |store| store.desktop_set_queue_paused(paused)).await?;
    queue.workers.wake();
    Ok(result)
}

#[tauri::command]
async fn youtube_subscriptions_recurring_paused(
    state: State<'_, Arc<SurrealTrial>>,
) -> Result<bool, String> {
    query_store(state, SurrealTrial::desktop_recurring_paused).await
}

#[tauri::command]
async fn youtube_subscriptions_stop_recurring(
    state: State<'_, Arc<SurrealTrial>>, app: tauri::AppHandle,
) -> Result<bool, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let result = query_store(state, |store| store.desktop_set_recurring_paused(true)).await?;
    queue.workers.wake();
    Ok(result)
}

#[tauri::command]
async fn jobs_start_selected_downloads(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    job_ids: Vec<String>, mode: String,
) -> Result<jobs::SelectedDownloadStartReceipt, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let result = query_store(state, move |store| store.desktop_start_selected_downloads(&paths, &job_ids, &mode)).await?;
    queue.workers.wake();
    Ok(result)
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_cancel(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    job_id: Option<String>, jobId: Option<String>,
) -> Result<(), String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let id = job_id.or(jobId).ok_or("missing required key jobId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_cancel_job(&paths, &id)).await?;
    queue.workers.wake();
    Ok(())
}

#[tauri::command]
#[allow(non_snake_case)]
async fn jobs_retry(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    job_id: Option<String>, jobId: Option<String>,
) -> Result<jobs::JobRow, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let id = job_id.or(jobId).ok_or("missing required key jobId")?;
    let paths = paths.inner().clone();
    let result = query_store(state, move |store| store.desktop_retry_job(&paths, &id)).await?;
    queue.workers.wake();
    Ok(result)
}

#[tauri::command]
fn config_youtube_auth_get(paths: State<'_, AppPaths>) -> Result<super::YoutubeAuthStatus, String> {
    let config = config::load_youtube_auth_config(&paths).map_err(auth_error)?;
    super::youtube_auth_status(&paths, &config)
}

/// Signs VoxVulgi out of YouTube. Signing in happens only in the sign-in window.
#[tauri::command]
fn config_youtube_auth_clear(
    paths: State<'_, AppPaths>,
    expected_credential_generation: Option<u64>,
    expected_credential_fingerprint: Option<String>,
) -> Result<super::YoutubeAuthStatus, String> {
    let _guard = super::YOUTUBE_AUTH_OPERATION_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock().map_err(|_| "YouTube auth operation lock is poisoned")?;
    super::save_normalized_youtube_auth_locked(
        &paths, config::YoutubeAuthConfig::default(), expected_credential_generation, expected_credential_fingerprint,
    )
}

#[tauri::command]
async fn config_youtube_auth_preflight(
    store: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, url: Option<String>,
) -> Result<jobs::YoutubeAuthPreflightResult, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "config_youtube_auth_preflight");
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = super::YOUTUBE_AUTH_OPERATION_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock().map_err(|_| "YouTube auth operation lock is poisoned")?;
        jobs::surreal_youtube_auth_preflight(&paths, url, &store).map_err(auth_error)
    }).await.map_err(|error| error.to_string())?
}

/// The phase of the running YouTube sign-in test; Options shows it while the test runs.
#[tauri::command]
fn config_youtube_auth_preflight_progress() -> Option<jobs::YoutubeAuthPreflightProgress> {
    jobs::youtube_auth_preflight_progress()
}

fn instagram_auth_status(revision: jobs::InstagramAuthRevision) -> super::InstagramAuthConfigStatus {
    super::InstagramAuthConfigStatus {
        configured: revision.configured,
        manual_cookie_configured: revision.manual_cookie_configured,
        credential_generation: revision.credential_generation,
        credential_fingerprint: revision.credential_fingerprint,
        cleanup_warning: revision.cleanup_warning,
    }
}

#[tauri::command]
async fn config_instagram_auth_get(
    store: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<super::InstagramAuthConfigStatus, String> {
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        store.desktop_instagram_auth_revision(&paths).map(instagram_auth_status).map_err(auth_error)
    }).await.map_err(|error| error.to_string())?
}

/// Signs VoxVulgi out of Instagram. Signing in happens only in the sign-in window.
#[tauri::command]
async fn config_instagram_auth_clear(
    store: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    expected_credential_generation: Option<u64>, expected_credential_fingerprint: Option<String>,
) -> Result<super::InstagramAuthConfigStatus, String> {
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let receipt = store.desktop_replace_instagram_auth(
            &paths, None, expected_credential_generation, expected_credential_fingerprint.as_deref(),
        ).map_err(auth_error)?;
        Ok(super::InstagramAuthConfigStatus {
            configured: receipt.configured,
            manual_cookie_configured: receipt.manual_cookie_configured,
            credential_generation: receipt.credential_generation,
            credential_fingerprint: receipt.credential_fingerprint,
            cleanup_warning: receipt.cleanup_warning,
        })
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn config_instagram_auth_preflight(
    store: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, url: Option<String>,
) -> Result<jobs::InstagramAuthPreflightResult, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "config_instagram_auth_preflight");
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        store.desktop_instagram_auth_preflight(&paths, url).map_err(auth_error)
    }).await.map_err(|error| error.to_string())?
}

fn auth_error(error: voxvulgi_engine::EngineError) -> String {
    jobs::redact_auth_credential_locators(&error.to_string())
}

/// App commands answer the main window only. The sign-in window shows remote pages, and Tauri
/// checks its access list for plugin commands only: without this gate a page loaded in any other
/// window could call the app's commands.
fn main_window_commands<R: tauri::Runtime>(
    commands: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        if invoke.message.webview_ref().label() != "main" {
            invoke.resolver.reject("This window cannot use VoxVulgi commands");
            return true;
        }
        commands(invoke)
    }
}

#[tauri::command]
async fn config_tiktok_auth_get(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<jobs::TiktokAuthStatus, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_tiktok_auth_status(&paths).map_err(auth_error)).await
}

/// "Test sign-in" for TikTok: asks TikTok whether the saved session is signed in.
#[tauri::command]
async fn config_tiktok_auth_preflight(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<jobs::TiktokAuthPreflightResult, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "config_tiktok_auth_preflight");
    let (store, paths) = (Arc::clone(&state), paths.inner().clone());
    tauri::async_runtime::spawn_blocking(move || store.desktop_tiktok_auth_preflight(&paths).map_err(auth_error))
        .await.map_err(|error| error.to_string())?
}

/// Signs VoxVulgi out of TikTok. Signing in happens only in the sign-in window.
#[tauri::command]
async fn config_tiktok_auth_clear(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<jobs::TiktokAuthStatus, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_replace_tiktok_auth(&paths, None).map_err(auth_error)).await
}

#[tauri::command]
async fn diagnostics_capture_panel_transition(
    paths: State<'_, AppPaths>, page: String, transition_id: u64, span_id: String,
    parent_span_id: Option<String>,
) -> Result<super::DiagnosticsPanelTransitionReceipt, String> {
    let paths = paths.inner().clone();
    tauri::async_runtime::spawn_blocking(move || super::activate_panel_capture_before_navigation(
        &paths, &page, transition_id, &span_id, parent_span_id.as_deref(),
    )).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn diagnostics_capture_panel_transition_cancel(
    paths: State<'_, AppPaths>, incident_id: String, span_id: String,
) -> Result<bool, String> {
    super::cancel_superseded_panel_capture(&paths, incident_id.trim(), span_id.trim())
}

/// WP-0367: `--surreal-sourcebook-fixture-origins=<origin>[,<origin>...]` (decision fixture-host), checked by the host.
fn sourcebook_fixture_origins(args: &[String]) -> Result<Vec<std::net::SocketAddr>, String> {
    args.iter().find_map(|arg| arg.strip_prefix("--surreal-sourcebook-fixture-origins=")).map_or(Ok(Vec::new()), voxvulgi_sourcebook_host::parse_fixture_origins)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Startup {
    NormalCopy,
    Installed,
    InstalledProof,
}

impl Startup {
    fn installed(self) -> bool {
        matches!(self, Self::Installed | Self::InstalledProof)
    }

    fn hidden(self) -> bool {
        self != Self::Installed
    }

    fn profile(self) -> &'static str {
        match self {
            Self::NormalCopy => "surrealdb_normal_start_copy",
            Self::Installed => "surrealdb_installed",
            Self::InstalledProof => "surrealdb_installed_profile_proof",
        }
    }
}

/// A hidden launch has no window that could show a failed startup and never publishes its
/// bridge, so it ends the process with this code instead of idling unseen. A visible launch
/// keeps its window, which shows the error.
fn startup_failure_exit_code(startup: Startup) -> Option<i32> {
    startup.hidden().then_some(1)
}

/// The exit code a failed hidden startup asked for. The Tauri event loop ends with code 0
/// whatever `AppHandle::exit` was given, so the `RunEvent::Exit` arm ends the process with this
/// code itself after the normal shutdown work.
static FAILED_STARTUP_EXIT_CODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn exit_failed_hidden_startup(app: &tauri::AppHandle, startup: Startup) {
    if let Some(code) = startup_failure_exit_code(startup) {
        FAILED_STARTUP_EXIT_CODE.store(code, std::sync::atomic::Ordering::SeqCst);
        app.exit(code);
    }
}

/// The code the process must end with once shutdown work is done; `None` after a normal run.
fn failed_startup_exit_code() -> Option<i32> {
    Some(FAILED_STARTUP_EXIT_CODE.load(std::sync::atomic::Ordering::SeqCst)).filter(|code| *code != 0)
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let a = a.to_string_lossy().to_lowercase();
    let b = b.to_string_lossy().to_lowercase();
    a == b || a.strip_prefix(&b).is_some_and(|s| s.starts_with(std::path::MAIN_SEPARATOR))
        || b.strip_prefix(&a).is_some_and(|s| s.starts_with(std::path::MAIN_SEPARATOR))
}

fn resolve_startup_dirs(
    startup: Startup, app: &tauri::App,
) -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
    // Tauri 2.10 resolves both paths via Windows known folders, independent of the shell environment.
    let installed_data = app.path().app_data_dir()?;
    let installed_local_data = app.path().app_local_data_dir()?;
    if !startup.hidden() {
        if std::env::var_os(super::AGENT_HEADLESS_BASE_DIR_ENV).is_some() {
            return Err("Use the installed-profile proof flag with an isolated profile override".into());
        }
        let metadata = std::fs::symlink_metadata(&installed_data)?;
        if !metadata.is_dir() || redirected(&metadata) {
            return Err("The installed VoxVulgi data directory must be an ordinary directory".into());
        }
        return Ok((installed_data.canonicalize()?, installed_local_data));
    }
    let requested = super::resolve_agent_headless_base_dir(installed_data.clone(), true)?;
    let profile = requested.canonicalize()?;
    for protected in [installed_data, installed_local_data] {
        let protected = match protected.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let parent = protected.parent().ok_or("Invalid installed profile root")?;
                parent.canonicalize()?.join(protected.file_name().ok_or("Invalid installed profile name")?)
            }
            Err(error) => return Err(error.into()),
        };
        if overlaps(&profile, &protected) {
            return Err("Migration profile overlaps installed application data".into());
        }
    }
    if startup == Startup::InstalledProof && redirected(&std::fs::symlink_metadata(&requested)?) {
        return Err("Installed-profile proof requires an ordinary profile directory".into());
    }
    let local_data = profile.join("installed_local_app_data");
    Ok((profile, local_data))
}

fn redirected(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn hidden_webview(profile: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let requested = profile.join("webview");
    std::fs::create_dir_all(&requested)?;
    let webview = requested.canonicalize()?;
    if webview != requested {
        return Err("Migration WebView must stay inside the isolated profile".into());
    }
    if let Some(configured) = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER") {
        if Path::new(&configured).canonicalize()? != webview {
            return Err("Migration WebView override must match the isolated profile".into());
        }
    }
    Ok(webview)
}

fn validate_proof_paths(paths: &AppPaths) -> Result<(), String> {
    let root = &paths.base_dir;
    let require_inside = |path: &Path| -> Result<(), String> {
        let canonical = path.canonicalize().map_err(|error| error.to_string())?;
        if !canonical.starts_with(root) {
            return Err("Installed-profile proof path resolves outside the copy".into());
        }
        Ok(())
    };
    for dir in [paths.runtime_root(), paths.runtime_generation_root(), paths.config_dir().as_path()] {
        if dir.exists() { require_inside(dir)?; }
    }
    if let Some(dir) = paths.diagnostics_trace_dir_override().map_err(|error| error.to_string())? {
        require_inside(&dir)?;
    }
    Ok(())
}

struct NativeDesktop {
    store: Arc<SurrealTrial>,
    migration: VerifiedMigration,
    queue: Option<DesktopQueue>,
    sourcebook: Arc<voxvulgi_sourcebook_host::Host>,
    #[cfg(windows)]
    runtime: Option<DesktopSurrealRuntime>,
}

impl NativeDesktop {
    fn initialize(
        paths: &AppPaths, startup: Startup, run_queue: bool,
        cli: Option<&Path>, origin: Option<&str>, smb_output: Option<&Path>, fixture_origins: Vec<std::net::SocketAddr>,
        canceled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        #[cfg(windows)]
        let runtime = match startup {
            Startup::Installed | Startup::InstalledProof => Some(first_launch::start_installed(
                paths, cli.ok_or("Bundled SurrealDB resource is unavailable")?, &canceled,
            )?),
            Startup::NormalCopy => Some(first_launch::start(paths)?),
        };
        #[cfg(not(windows))]
        {
            let _ = cli;
            return Err("The owned SurrealDB desktop requires Windows".into());
        }
        let store = {
            #[cfg(windows)]
            if let Some(runtime) = &runtime {
                Ok(runtime.store().clone())
            } else {
                SurrealTrial::connect(&paths.base_dir)
            }
            #[cfg(not(windows))]
            SurrealTrial::connect(&paths.base_dir)
        }?;
        // Every request of the start may wait for a slow disk; errors name the step.
        let _phase = store.startup_phase("desktop start");
        let migration = store.verified_migration()?;
        // Before anything writes a job, also in Safe Mode: a job index that an earlier run left
        // unfinished refuses every write to the jobs until it is built again.
        store.prepare_auto_retry().map_err(|error| format!("SurrealDB job indexes failed to prepare: {error}"))?;
        // WP-0359: Sourcebook tables and the safety-copy repair, also in Safe Mode, before any
        // queue work; a failing DEFINE fails the start through the `db_schema` error path.
        let sourcebook = sourcebook_commands::schema_step(&store, paths, startup)?;
        if let Err(message) = sourcebook_buckets::recover(&sourcebook) {
            eprintln!("Sourcebook filing pending. {message}");
        } else if let Some(target) = std::env::args_os().skip(1)
            .filter_map(|s| s.into_string().ok())
            .find_map(|s| s.strip_prefix("--move-sourcebook-to=").map(str::to_owned))
        {
            // Complete the operator's move before installing capture ports and starting workers.
            match sourcebook.data_dir_set(&target, false) {
                Ok(_) => eprintln!("Sourcebook storage move verified."),
                Err(e) => eprintln!("Sourcebook storage move refused: {}", e.message),
            }
        }
        let fetch_info = sourcebook_commands::install_fetch(&sourcebook, fixture_origins);
        eprintln!("Sourcebook fetch: {} with {} fixture origins", fetch_info["client_name"], fetch_info["fixture_origins"].as_array().map_or(0, Vec::len));
        // The mark of a whole build is written whether or not queue workers run (Safe Mode), so
        // the next start builds nothing again.
        {
            let marking = store.clone();
            let _ = std::thread::Builder::new().name("vv-job-index-mark".into()).spawn(move || {
                if let Err(error) = marking.mark_auto_retry_indexes_when_built(Duration::from_secs(6 * 3600)) {
                    eprintln!("Job index readiness could not be recorded: {error}");
                }
            });
        }
        if canceled() { return Err("Desktop startup was cancelled".into()); }
        let queue = if run_queue {
            let ownership = std::fs::OpenOptions::new().create(true).truncate(false)
                .read(true).write(true).open(paths.base_dir.join("surreal_desktop_queue.lock"))
                .map_err(|error| format!("SurrealDB queue ownership unavailable: {error}"))?;
            ownership.try_lock().map_err(|error| format!("SurrealDB queue is already open: {error}"))?;
            store.prepare_desktop_worker_queue()
                .map_err(|error| format!("SurrealDB queue recovery failed: {error}"))?;
            let admission = store.desktop_prepare_legacy_queue_admission(paths)
                .map_err(|error| format!("SurrealDB queue admission failed: {error}"))?;
            eprintln!("SurrealDB queue admission: {}", serde_json::to_string(&admission).map_err(|error| error.to_string())?);
            let refreshes = store.desktop_prepare_legacy_youtube_refreshes()
                .map_err(|error| format!("SurrealDB refresh admission failed: {error}"))?;
            eprintln!("SurrealDB refresh admission: {}", serde_json::to_string(&refreshes).map_err(|error| error.to_string())?);
            store.prepare_desktop_localization_runs()
                .map_err(|error| format!("SurrealDB Localization runs failed to initialize: {error}"))?;
            if canceled() { return Err("Desktop startup was cancelled".into()); }
            if !startup.hidden() {
                // The startup checks run after publication, with the other background work of a start.
                voxvulgi_engine::provider_start_gate::expect_startup_checks(paths);
            }
            let workers = SurrealTrialWorkers::start_desktop_with_still_analysis(
                &store, paths, origin, smb_output, startup == Startup::Installed,
                sourcebook_stills::executor(Arc::clone(&sourcebook), store.clone()),
            )?;
            let workers = Arc::new(workers);
            sourcebook.bind_video_workers(&workers);
            Some(DesktopQueue { workers, _ownership: ownership })
        } else { None };
        Ok(Self { store: Arc::new(store), migration, queue, sourcebook, #[cfg(windows)] runtime })
    }

    fn publish(
        self, app: &tauri::AppHandle, paths: AppPaths, startup: Startup,
        bootstrap: &DesktopBootstrap, tracker: Arc<Mutex<super::StartupTracker>>, cli_safe_mode: bool,
    ) -> Result<(), String> {
        #[cfg(windows)]
        if let Some(runtime) = self.runtime { app.manage(Mutex::new(runtime)); }
        let safe_mode = self.queue.is_none();
        if let Some(queue) = self.queue { app.manage(queue); }
        app.manage(Arc::clone(&self.store));
        app.manage(Arc::clone(&self.sourcebook));
        self.sourcebook.start_background();
        if !safe_mode { self.sourcebook.start_upkeep(); }
        {
            let mut state = super::agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            state.agent_headless = startup.hidden();
            state.safe_mode = safe_mode;
            state.runtime = Some(paths.runtime_provenance());
        }
        let profile = paths.base_dir.clone();
        // The shared command set reads `AppState`; it holds no database handle.
        for (phase, state) in [
            ("app_dirs", "ready"),
            ("job_runner", if safe_mode { "skipped" } else { "ready" }),
        ] {
            super::set_startup_phase(&tracker, &paths, phase, state, None);
        }
        // The SQLite desktop's runtime background work, after database readiness and never in
        // Safe Mode or a hidden launch: yt-dlp update check, offline-bundle hydration, and the
        // full-byte verification of the installed YouTube download helper with its progress.
        super::startup_background::start(
            Arc::clone(&self.store), &paths, &tracker, app.path().resource_dir().ok(), safe_mode, startup.hidden(),
        );
        app.manage(super::AppState {
            install_proof: None,
            paths: paths.clone(),
            safe_mode_enabled: Arc::new(std::sync::atomic::AtomicBool::new(safe_mode)),
            safe_mode_cli: cli_safe_mode,
            startup: tracker,
        });
        if !startup.hidden() {
            // Same freeze evidence the SQLite desktop records (WP-0221).
            let sampler = paths.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                super::append_diagnostics_trace_row_best_effort(
                    &sampler, "runtime_sample", serde_json::json!({"source": "background_sampler"}), "info",
                );
            });
            super::spawn_event_loop_skew_heartbeat(paths.clone());
        }
        if startup == Startup::Installed {
            // The SQLite desktop writes a subscription-list backup an hour after start and
            // daily after that (WP-0322); keep that protection for the installed profile.
            let (store, export_paths) = (Arc::clone(&self.store), paths.clone());
            std::thread::Builder::new().name("vv-subscriptions-export".into()).spawn(move || {
                let mut wait = Duration::from_secs(60 * 60);
                loop {
                    std::thread::sleep(wait);
                    wait = Duration::from_secs(24 * 60 * 60);
                    let (event, level, details) = match store.desktop_export_subscriptions_snapshot(&export_paths) {
                        Ok(receipt) => ("subscriptions_export_written", "info", serde_json::json!({
                            "path": receipt.path, "count": receipt.count, "providers": receipt.providers,
                        })),
                        Err(error) => ("subscriptions_export_failed", "warn", serde_json::json!({"error": error})),
                    };
                    super::append_diagnostics_trace_row_best_effort(&export_paths, event, details, level);
                }
            }).map_err(|error| format!("Could not start the subscription backup: {error}"))?;
        }
        // As the SQLite desktop does when background work runs (never headless or in safe mode):
        // finish or roll back a library root move that a crash interrupted.
        if startup == Startup::Installed && !safe_mode {
            root_rebind_queue_startup_recovery(Arc::clone(&self.store), paths.clone());
        }
        app.manage(paths);
        app.manage(startup);
        let _ = super::AGENT_APP_HANDLE.set(app.clone());
        MIGRATION.set(self.migration).map_err(|_| "SurrealDB desktop already started")?;
        PROFILE_KIND.set(startup.profile()).map_err(|_| "SurrealDB profile already selected")?;
        bootstrap.mark_ready();
        if let Some(paths) = app.try_state::<AppPaths>() { agent_seats::load(&paths); }
        super::spawn_agent_bridge(&profile);
        Ok(())
    }
}

pub(super) fn run(args: &[String], startup: Startup) -> Result<(), Box<dyn std::error::Error>> {
    if !startup.installed() && !args.iter().any(|arg| arg == "--agent-headless") {
        return Err("SurrealDB copy startup requires --agent-headless and an explicit isolated profile".into());
    }
    if startup == Startup::InstalledProof && args.get(1..).is_none_or(|args| args != [INSTALLED_PROOF_FLAG]) {
        return Err("Installed-profile proof accepts only its explicit isolated launch flag".into());
    }
    if startup == Startup::Installed && args.iter().any(|arg| {
        arg.starts_with("--surreal-") || arg.starts_with("--offline-install-proof")
    }) {
        return Err("Installed SurrealDB startup does not accept test-profile options".into());
    }
    let public_job = sourcebook_commands::public_job_seat(args, startup)?;
    let cli_safe_mode = args.iter().any(|arg| arg == "--safe-mode");
    let worker_origin = args.iter().find_map(|arg| arg.strip_prefix("--surreal-worker-origin=")).map(str::to_owned);
    let smb_outputs: Vec<_> = args.iter().filter_map(|arg| arg.strip_prefix("--surreal-smb-test-output=")).collect();
    let fixture_origins = sourcebook_fixture_origins(args)?;
    let smb_output = match smb_outputs.as_slice() {
        [] => None,
        [path] if startup == Startup::NormalCopy && worker_origin.is_some() => Some(std::path::PathBuf::from(path)),
        _ => return Err("SMB output proof requires the normal isolated desktop and an owned media fixture".into()),
    };
    let mut context = tauri::generate_context!();
    let window = context.config().app.windows.first().ok_or("Missing main window")?.clone();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    super::request_desktop_exit(window.app_handle(), false);
                }
            }
        })
        .register_asynchronous_uri_scheme_protocol(sourcebook_tiles::SCHEME, sourcebook_tiles::handle)
        .setup(move |app| {
            // The engine reports storage probes, provider metadata writes and queue maintenance
            // through this sink. It appends rows to the diagnostics trace of the profile its
            // caller names and touches no database. Without it those rows are dropped.
            let _ = voxvulgi_engine::diagnostics::install_trace_sink(Arc::new(|paths, event, level, details| {
                let _ = super::append_diagnostics_trace_row_best_effort(paths, event, details, level);
            }));
            let (profile, local_data) = resolve_startup_dirs(startup, app)?;
            let preferences = ui_preferences::prepare(app, &profile, startup.hidden())?;
            let bootstrap = Arc::new(DesktopBootstrap::new());
            app.manage(Arc::clone(&bootstrap));
            let mut builder = tauri::WebviewWindowBuilder::from_config(app, &window)?.visible(false);
            if startup.hidden() { builder = builder.data_directory(hidden_webview(&profile)?); }
            let window = builder.build()?;
            drop(preferences);
            if startup.hidden() {
                super::hide_agent_headless_window(&window)?;
            } else {
                window.show()?;
                window.set_focus()?;
            }
            let handle = app.handle().clone();
            let version = app.package_info().version.to_string();
            let cli = if startup.installed() {
                Some(app.path().resolve("runtime/surrealdb/surreal.exe", tauri::path::BaseDirectory::Resource)?)
            } else { None };
            let worker_origin = worker_origin.clone();
            let fixture_origins = fixture_origins.clone();
            let smb_output = smb_output.clone();
            let public_job = public_job.clone();
            let worker = std::thread::Builder::new().name("desktop-surrealdb-startup".into()).spawn(move || {
                let tracker = Arc::new(Mutex::new(super::StartupTracker::new()));
                // A hidden app never publishes its bridge when these checks fail, so record why in
                // stderr and in the profile's diagnostics trace as well as in the bootstrap status.
                let fail_app_dirs = |error: String| {
                    eprintln!("VoxVulgi startup failed: {error}");
                    let fallback = AppPaths::new(profile.clone());
                    super::set_startup_phase(&tracker, &fallback, "app_dirs", "error", Some(error.clone()));
                    let _ = super::flush_diagnostics_trace_queue(&fallback, Duration::from_secs(5));
                    bootstrap.fail(error);
                    exit_failed_hidden_startup(&handle, startup);
                };
                let paths = if startup.installed() {
                    let runtime = local_data.join("runtime");
                    if startup == Startup::InstalledProof && runtime.exists()
                        && runtime.canonicalize().is_ok_and(|path| !path.starts_with(&profile))
                    {
                        fail_app_dirs("Installed-profile proof runtime resolves outside the copy".into());
                        return;
                    }
                    // An installed launch whose managed runtime fails verification still starts:
                    // it stays managed, fails closed on that runtime, and Diagnostics > Data and
                    // runtime shows the reason. A hidden proof launch has no window to show it in
                    // and is refused with the same reason.
                    match AppPaths::installed(profile.clone(), runtime.clone(), &version) {
                        Err(error) if startup == Startup::Installed => {
                            eprintln!("VoxVulgi managed runtime is invalid: {error}");
                            Ok(AppPaths::invalid_managed(profile.clone(), runtime, error))
                        }
                        result => result,
                    }
                } else { Ok(AppPaths::new(profile.clone())) };
                let paths = match paths {
                    Ok(paths) => paths,
                    Err(error) => { fail_app_dirs(error); return; }
                };
                if startup.hidden() {
                    if let Err(error) = validate_proof_paths(&paths) {
                        fail_app_dirs(error);
                        return;
                    }
                }
                let run_queue = !startup.installed() || (!cli_safe_mode
                    && !config::load_safe_mode_config(&paths).is_ok_and(|settings| settings.enabled));
                if !bootstrap.begin_database_initialization() { return; }
                super::set_startup_phase(&tracker, &paths, "db_schema", "running", None);
                // A request that waits long says so in the startup state, with the statement and step.
                let watching = Arc::new(std::sync::atomic::AtomicBool::new(true));
                {
                    let (watching, tracker, paths) = (Arc::clone(&watching), Arc::clone(&tracker), paths.clone());
                    let _ = std::thread::Builder::new().name("vv-startup-slow-storage".into()).spawn(move || {
                        let mut reported = None;
                        while watching.load(std::sync::atomic::Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_secs(5));
                            let Some((label, waited)) = voxvulgi_engine::surreal_trial::slowest_request() else { continue };
                            if waited < Duration::from_secs(15) || !watching.load(std::sync::atomic::Ordering::Relaxed) { continue; }
                            let message = format!("Storage is slow: waiting {} s for the database ({label})", waited.as_secs());
                            if reported.as_ref() != Some(&label) || waited.as_secs() % 30 < 5 {
                                super::set_startup_phase(&tracker, &paths, "db_schema", "running", Some(message));
                                reported = Some(label);
                            }
                        }
                    });
                }
                let outcome = NativeDesktop::initialize(
                    &paths, startup, run_queue, cli.as_deref(), worker_origin.as_deref(), smb_output.as_deref(), fixture_origins,
                    || bootstrap.snapshot().phase == super::desktop_bootstrap::DesktopBootstrapPhase::Cancelled,
                );
                watching.store(false, std::sync::atomic::Ordering::Relaxed);
                let native = match outcome {
                    Ok(native) => native,
                    Err(error) => {
                        eprintln!("VoxVulgi startup failed: {error}");
                        super::set_startup_phase(&tracker, &paths, "db_schema", "error", Some(error.clone()));
                        let _ = super::flush_diagnostics_trace_queue(&paths, Duration::from_secs(5));
                        bootstrap.fail(format!("SurrealDB startup failed: {error}"));
                        exit_failed_hidden_startup(&handle, startup);
                        return;
                    }
                };
                super::set_startup_phase(&tracker, &paths, "db_schema", "ready", None);
                if let Some(seat) = public_job.as_deref() {
                    if bootstrap.snapshot().phase == super::desktop_bootstrap::DesktopBootstrapPhase::InitializingDatabase {
                        sourcebook_commands::prepare_public_job(&native.sourcebook, &paths, seat, native.queue.is_some());
                    }
                }
                let app = handle.clone();
                let continuation = Arc::clone(&bootstrap);
                if let Err(error) = handle.run_on_main_thread(move || {
                    if continuation.snapshot().phase == super::desktop_bootstrap::DesktopBootstrapPhase::InitializingDatabase {
                        if let Err(error) = native.publish(&app, paths, startup, &continuation, tracker, cli_safe_mode) {
                            continuation.fail(error);
                            exit_failed_hidden_startup(&app, startup);
                        }
                    }
                }) {
                    bootstrap.fail(error.to_string());
                    exit_failed_hidden_startup(&handle, startup);
                }
            })?;
            app.manage(DesktopStartupWorker(Mutex::new(Some(worker))));
            Ok(())
        })
        .invoke_handler(main_window_commands(tauri::generate_handler![
            super::desktop_bootstrap_status, ui_preferences::desktop_ui_preferences_snapshot,
            ui_preferences::desktop_ui_preferences_set, super::window_close,
            // WP-0353: commands that need neither the SQLite app state nor the database.
            super::window_minimize, super::window_toggle_maximize,
            super::admin_save_snapshot, super::admin_save_dump,
            super::tools_phase2_packs_setup_estimate, super::tools_phase2_packs_install_plan,
            super::jobs_log_retention_policy,
            // WP-0353 shared command set: the SQLite desktop's own command functions. Those that
            // never reach SQLite work as they are; the rest fail with the retired-SQLite error
            // until a SurrealDB-native replacement below takes their place.
            // BEGIN shared commands
            super::agent_freeze_dump_now, super::config_batch_on_import_set,
            super::config_diarization_optional_clear_token, super::config_diarization_optional_set, super::config_diarization_optional_status, 
            super::diagnostics_capture_arm, super::diagnostics_capture_disarm,
            super::diagnostics_capture_status, super::diagnostics_clear_cache, 
            super::diagnostics_freeze_self_test_arm, super::diagnostics_generate_licensing_report, super::diagnostics_info, super::diagnostics_storage_breakdown,
            super::diagnostics_thumbnail_cache_clear, super::diagnostics_thumbnail_cache_status, super::diagnostics_trace_clear, super::diagnostics_trace_dir_set,
            super::diagnostics_trace_dir_status, super::diagnostics_trace_dir_use_default, super::diagnostics_trace_recent, super::diagnostics_trace_write_event,
            super::download_engine_probe_selected, super::download_engine_rollback, super::download_engine_select, super::download_engine_select_packaged,
            super::download_engine_set_custom, super::download_engine_status, super::download_engine_update_now, super::download_presets_catalog_set,
            super::download_presets_default_safety_patch, super::download_presets_export_json, super::download_presets_import_json, super::downloads_dir_set,
            super::downloads_dir_use_default, super::downloads_feature_root_set, super::downloads_feature_root_use_default, super::glossary_export,
            super::glossary_export_csv, super::glossary_import, super::glossary_import_csv, super::glossary_set,
            
            super::jobs_batch_operation_get, 
            
            
            
            super::jobs_item_artifact_retention_policy,
            super::jobs_prune_logs, 
            
            
            
            
            super::localization_pipeline_preset_apply, 
            
            
            super::models_install, super::models_install_demo,
            super::models_inventory, 
            super::provider_verification_foreground_demand, 
            super::root_rebind_status, super::root_rebind_task_cancel,
            super::root_rebind_task_status, super::shell_open_parent_dir, super::shell_open_path, super::shell_paths_status,
            super::shell_reveal_path, super::startup_status, 
            super::subscriptions_export_settings_get, super::subscriptions_export_settings_set, super::tools_demucs_install, super::tools_demucs_status,
            super::tools_diarization_install, super::tools_diarization_status, super::tools_ffmpeg_install, super::tools_ffmpeg_status,
            super::tools_js_runtime_install, super::tools_js_runtime_status, super::tools_pack_integrity_manifest_generate, super::tools_pack_integrity_manifest_status,
            super::tools_performance_tier_status, super::tools_python_install,
            super::tools_python_portable_install, super::tools_python_portable_status, super::tools_python_status, super::tools_spleeter_install,
            super::tools_spleeter_status, super::tools_tts_preview_install, super::tools_tts_preview_pyttsx3_voices,
            super::tools_tts_preview_status, super::tools_tts_voice_preserving_local_v1_install, super::tools_ytdlp_install, super::tts_manifest_clone_segments,
            
            super::voice_backend_adapter_apply_starter_recipe, super::voice_backend_adapter_delete,
            super::voice_backend_adapter_probe, super::voice_backend_adapter_upsert, super::voice_backend_adapters_list, super::voice_backends_catalog,
            super::voice_backends_recommend, super::voice_backends_snapshot, super::voice_benchmark_history_list,
            super::voice_benchmark_leaderboard_export, super::voice_benchmark_load, 
            
            super::voice_cleanup_list_for_speaker, super::voice_cleanup_run_for_speaker, 
            
            
            super::voice_reference_candidates_load, 
            super::voice_reference_curation_load, 
            
            
            
            
            
            
            
            // END shared commands
            // SurrealDB-native replacements for shared commands.
            self::safe_mode_set,
            // BEGIN native replacements (one line per work package)
            // voice_templates
            self::voice_cast_packs_get, self::voice_templates_create_from_item, self::voice_templates_update_speaker, self::voice_templates_delete,
            self::voice_templates_add_reference, self::voice_templates_remove_reference, self::voice_templates_apply_to_item, self::voice_cast_packs_apply_to_item,
            self::voice_templates_clear_voice_plan_default, self::voice_cast_packs_clear_voice_plan_default, self::voice_templates_promote_benchmark_candidate_default, self::voice_cast_packs_promote_benchmark_candidate_default,
            self::voice_cast_packs_create_from_template, self::voice_cast_packs_update, self::voice_cast_packs_delete, self::jobs_enqueue_localization_batch_v1,
            // voice_library
            self::voice_library_suggest_for_item, self::voice_library_create, self::voice_library_update, self::voice_library_delete,
            self::voice_library_fork, self::voice_library_add_reference, self::voice_library_remove_reference, self::voice_library_create_from_item_speaker,
            self::voice_library_apply_to_item, self::voice_reference_candidates_generate, self::voice_reference_candidates_apply, self::voice_reference_curation_generate,
            self::voice_reference_curation_apply, self::item_voice_plan_promote_recommendation, self::item_voice_plan_promote_benchmark_candidate,
            // library
            self::library_youtube_single_history, self::library_youtube_single_unclassified_total, self::library_thumbnail_data_url, self::youtube_subscriptions_thumbnail_batch,
            self::video_libraries_upsert, self::video_libraries_set_active, self::video_libraries_remove, self::youtube_subscriptions_export_json,
            self::youtube_subscriptions_import_json, self::subscriptions_export_now, self::youtube_subscription_videos, self::library_list_youtube_video_candidates,
            // jobs_write
            self::jobs_cancel_all, self::jobs_delete_terminal, self::jobs_delete_terminal_matching_search, self::jobs_clear_failed_for_item,
            self::jobs_cleanup_preview, self::jobs_flush_cache, self::jobs_backfill_titles_for_batch, self::jobs_retry_batch_failed_dry_run,
            self::jobs_retry_batch_failed, self::jobs_repair_batch, self::jobs_batch_operation_start, self::jobs_recover_orphaned_running,
            self::jobs_purge_terminal_history,
            // diagnostics
            self::diagnostics_app_state_snapshot, self::diagnostics_export_app_state_snapshot, self::diagnostics_export_bundle,
            // jobs_read
            self::jobs_search_page, self::jobs_search, self::jobs_list_for_item, self::jobs_batch_detail,
            self::jobs_export_unresolved_batch, self::item_outputs_many, self::jobs_subscription_index_status, self::jobs_runtime_settings_get,
            self::jobs_runtime_settings_set, self::jobs_terminal_retention_get, self::jobs_terminal_retention_set, self::jobs_track_runtime_set,
            // protection
            self::youtube_protection_snapshot_get, self::youtube_protection_tuning_get, self::youtube_protection_tuning_set, self::youtube_protection_tuning_reset,
            self::antibot_pacing_get, self::antibot_pacing_set, self::provider_metadata_repair_status, self::provider_metadata_repair_page,
            self::provider_metadata_repair_reset, self::youtube_protection_status_get, self::youtube_protection_history_get, self::youtube_protection_history_export,
            self::youtube_protection_history_reset, self::youtube_protection_history_replay, self::youtube_protection_return_to_baseline, self::youtube_controlled_probe,
            // archive_admin
            self::library_canonical_record_remove, self::library_canonical_media_relocate, self::library_canonical_source_replace, self::youtube_subscriptions_import_existing_downloads,
            self::video_library_bundle_export, self::library_download_lineage_backfill_step,
            // media_cleanup
            self::media_cleanup_latest, self::media_cleanup_get, self::media_cleanup_groups, self::media_cleanup_variants,
            self::media_cleanup_reconciliation_preview,
            // diagnostics
            self::tools_phase2_packs_install_latest_state,
            // media_cleanup
            self::media_cleanup_create, self::media_cleanup_inventory_advance, self::media_cleanup_hash_advance, self::media_cleanup_group_decide,
            self::media_cleanup_reconciliation_apply, self::media_cleanup_apply, self::media_cleanup_rollback,
            // root_rebind
            self::root_rebind_dry_run, self::root_rebind_prepare, self::root_rebind_apply, self::root_rebind_rollback,
            self::root_rebind_recover,
            // archive_admin
            self::youtube_subscriptions_seed_archive_scan,
            self::youtube_queue_identity_reconcile, self::subscription_projections_rebuild,
            // job_types
            self::jobs_enqueue_dummy, self::jobs_enqueue_clean_vocals_v1, self::jobs_enqueue_tts_preview_pyttsx3_v1, self::jobs_enqueue_tts_neural_local_v1,
            self::jobs_enqueue_experimental_voice_backend_render_v1, self::jobs_enqueue_experimental_backend_batch_v1, self::jobs_enqueue_voice_ab_preview_v1, self::jobs_enqueue_install_phase2_packs_v1,
            self::tools_tts_neural_local_v1_install, self::tools_phase2_transfer_status, self::voice_benchmark_generate,
            // library_transfer
            self::video_library_bundle_import, self::video_library_metadata_transfer, self::library_resync_local_fallback,
            // END native replacements
            super::window_start_drag, super::window_start_resize_drag, super::window_restart,
            super::agent_report_state, super::agent_bridge_port,
            super::agent_snapshot_complete, super::agent_snapshot_settled, super::agent_dump_complete, super::agent_ui_request_complete,
            self::safe_mode_status, self::jobs_list, self::jobs_list_live,
            self::jobs_detail, self::jobs_overview, self::library_list, self::library_get_many,
            self::library_query, self::jobs_groups_page, self::jobs_group_members, self::jobs_progress_many,
            self::jobs_track_activity, self::jobs_activity_page, self::jobs_track_runtime_get,
            self::jobs_queued_download_batch_ids,
            self::library_query_rows, self::library_collection_snapshot, self::library_selection_snapshot,
            self::subscription_set_stopped, self::downloads_allow_again, self::playlist_exclusion_page, self::playlist_exclusion_matching_ids,
            self::playlist_exclude_selected, self::playlist_restore_selected, self::library_subscription_removal_history,
            self::library_file_delete, self::library_file_delete_plan, self::library_operator_deleted_redownload,
            self::library_get, self::localization_workspace_query, self::localization_workspace_list,
            self::localization_home_item_outputs, self::item_outputs, self::item_artifacts_list_v1, self::media_asset_allow,
            self::item_qc_report_v1_load, self::jobs_enqueue_qc_report_v1, self::jobs_enqueue_export_pack_v1,
            self::jobs_enqueue_import_local, self::jobs_enqueue_asr_local,
            self::jobs_enqueue_translate_local, self::jobs_enqueue_diarize_local_v1, self::translation_style_get,
            self::jobs_enqueue_localization_run_v1, self::jobs_enqueue_dub_voice_preserving_v1,
            self::jobs_enqueue_mix_dub_preview_v1, self::jobs_enqueue_mux_dub_preview_v1,
            self::jobs_enqueue_separate_audio_spleeter, self::jobs_enqueue_separate_audio_demucs_v1,
            self::tools_tts_neural_local_v1_status, self::tools_tts_voice_preserving_local_v1_status,
            self::translation_style_set, self::glossary_get,
            self::subtitles_list_tracks, self::speakers_list, self::item_voice_plan_get,
            self::subtitles_load_track, self::subtitles_save_new_version, self::speakers_upsert,
            self::subtitles_export_doc_srt, self::subtitles_export_doc_vtt,
            self::item_export_source_media, self::item_export_mux_preview_mp4,
            self::item_voice_plan_upsert, self::item_voice_plan_delete,
            self::voice_library_list, self::voice_library_get,
            self::voice_templates_list, self::voice_templates_get, self::voice_cast_packs_list,
            self::diagnostics_capture_panel_transition, self::diagnostics_capture_panel_transition_cancel,
            self::jobs_queue_control_get, self::jobs_queue_control_set,
            self::youtube_subscriptions_recurring_paused, self::youtube_subscriptions_stop_recurring,
            self::jobs_start_selected_downloads, self::jobs_cancel, self::jobs_retry,
            self::jobs_enqueue_download_batch, self::jobs_enqueue_selected_download_batch,
            self::jobs_enqueue_instagram_batch, self::jobs_enqueue_tiktok_batch, self::jobs_enqueue_image_batch,
            self::library_download_preflight, self::video_libraries_list,
            self::download_presets_get, self::downloads_dir_status,
            self::provider_transfer_settings_get, self::provider_transfer_settings_set,
            self::tools_ytdlp_status, self::tools_instagram_profile_provider_status,
            self::localization_pipeline_presets_get, self::localization_pipeline_presets_save,
            self::localization_pipeline_presets_delete, self::config_batch_on_import_get,
            self::youtube_subscriptions_list, self::youtube_subscription_groups_list,
            self::youtube_subscription_overview, self::youtube_subscriptions_update_source,
            self::library_archive_reconciliation, self::library_archive_recover_membership,
            self::library_file_actions,
            self::youtube_subscriptions_find_known_source, self::youtube_subscriptions_subscribe,
            self::youtube_subscriptions_upsert, self::youtube_subscriptions_set_library,
            self::youtube_subscriptions_set_manual_status, self::youtube_subscriptions_delete,
            self::youtube_subscriptions_output_dir, self::youtube_subscriptions_preview_output_dir,
            self::youtube_subscriptions_archive_stats, self::youtube_subscription_groups_upsert,
            self::youtube_subscription_groups_delete, self::youtube_subscription_groups_set_for_subscription,
            self::youtube_subscription_groups_clear_memberships,
            self::youtube_subscriptions_activity, self::subscription_download_activity,
            self::youtube_subscriptions_active_refresh_ids,
            self::instagram_subscriptions_list, self::tiktok_subscriptions_list, self::image_subscriptions_list,
            self::instagram_subscriptions_upsert, self::instagram_subscriptions_subscribe,
            self::instagram_subscriptions_output_dir, self::tiktok_subscriptions_upsert, self::tiktok_subscriptions_subscribe,
            self::youtube_subscriptions_queue_one, self::instagram_subscriptions_queue_one,
            self::tiktok_subscriptions_queue_one, self::instagram_subscriptions_delete, self::tiktok_subscriptions_delete,
            self::youtube_subscriptions_queue_all_active, self::youtube_subscriptions_update_all,
            self::youtube_subscriptions_queue_group, self::instagram_subscriptions_queue_all_active,
            self::tiktok_subscriptions_queue_all_active,
            self::image_subscriptions_upsert, self::image_subscriptions_archive,
            self::image_subscriptions_queue_one, self::image_subscriptions_queue_due,
            // Sign-in happens only in the sign-in window; these read, test and clear its session.
            self::config_youtube_auth_get, self::config_youtube_auth_clear,
            self::config_youtube_auth_preflight, self::config_youtube_auth_preflight_progress,
            self::config_instagram_auth_get, self::config_instagram_auth_clear,
            self::config_instagram_auth_preflight,
            self::config_tiktok_auth_get, self::config_tiktok_auth_clear, self::config_tiktok_auth_preflight,
            sign_in_window::sign_in_window_open, sign_in_window::sign_in_window_save,
            sign_in_window::sign_in_window_close,
            sourcebook_tiles::sourcebook_tile_cache_status, sourcebook_tiles::sourcebook_tile_cache_dir_set,
            sourcebook_tiles::sourcebook_tile_cache_dir_use_default,
            sourcebook_buckets::sourcebook_buckets,
            sourcebook_jobs::sourcebook_job_resume,
            sourcebook_jobs::sourcebook_job_amend,
            sourcebook_jobs::tasks::sourcebook_task_list,
            sourcebook_jobs::tasks::sourcebook_task_save,
            sourcebook_commands::sourcebook_search_keys_status, sourcebook_commands::sourcebook_search_keys_set,
            sourcebook_commands::sourcebook_invoke, sourcebook_commands::sourcebook_data_dir_status, sourcebook_commands::sourcebook_storage_usage,
            sourcebook_commands::sourcebook_data_dir_set, sourcebook_commands::sourcebook_data_dir_use_default,
            sourcebook_commands::sourcebook_data_dir_start_new,
            agent_seats::agent_seats_status, agent_seats::agent_seat_make,
            agent_seats::agent_seat_set_enabled, agent_seats::agent_seat_new_key,
        ]))
        .build(context)?
        .run(|app, event| {
            if matches!(&event, tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit) {
                if let Some(bootstrap) = app.try_state::<Arc<DesktopBootstrap>>() { bootstrap.cancel(); }
            }
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(worker) = app.try_state::<DesktopStartupWorker>() {
                    let worker = worker.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                    if let Some(worker) = worker { let _ = worker.join(); }
                }
                if let Some(queue) = app.try_state::<DesktopQueue>() {
                    queue.workers.stop();
                }
                sourcebook_tiles::shutdown(Duration::from_secs(2));
                sourcebook_commands::shutdown(app, Duration::from_secs(2));
                if let Some(store) = app.try_state::<Arc<ui_preferences::Store>>() {
                    if let Err(error) = store.close_and_drain(Duration::from_secs(30)) {
                        eprintln!("UI preference shutdown incomplete: {error}");
                    }
                }
                provider_probe::shutdown();
                voxvulgi_engine::tools::shutdown_youtube_po_provider();
                #[cfg(windows)]
                if let Some(runtime) = app.try_state::<std::sync::Mutex<DesktopSurrealRuntime>>() {
                    if let Ok(mut runtime) = runtime.lock() {
                        if let Err(error) = runtime.shutdown() {
                            eprintln!("SurrealDB shutdown failed: {error}");
                        }
                    }
                }
                if let Some(paths) = app.try_state::<AppPaths>() {
                    let _ = super::flush_diagnostics_trace_queue(&paths, Duration::from_secs(5));
                }
                super::cleanup_agent_bridge_files();
                if let Some(code) = failed_startup_exit_code() {
                    std::process::exit(code);
                }
            }
        });
    Ok(())
}

/// WP-0354 MT-04, VV-STARTUP-001..004 for the SurrealDB desktop. The SurrealDB counterpart of the
/// SQLite source-order tests `desktop_setup_keeps_database_gate_before_background_surfaces` and
/// `startup_database_gate_initializes_schema_and_reports_ready` in `lib.rs`: database readiness
/// (owned server start, store connection and verified migration or native bootstrap) precedes
/// the queue workers, the agent bridge and every other background surface, and a readiness
/// failure emits a `db_schema` startup error before the startup worker returns.
#[cfg(test)]
#[test]
fn wp0354_surreal_startup_keeps_database_gate_before_background_surfaces() {
    let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
    let section = |from: &str, to: &str| -> String {
        let start = source.find(from).unwrap_or_else(|| panic!("missing {from}"));
        let end = source[start..].find(to).unwrap_or_else(|| panic!("missing {to}")) + start;
        source[start..end].to_owned()
    };
    let ordered = |text: &str, markers: &[&str]| {
        let mut last = 0;
        for marker in markers {
            let at = text.find(marker).unwrap_or_else(|| panic!("missing startup marker: {marker}"));
            assert!(at >= last, "startup marker out of order: {marker}");
            last = at;
        }
    };
    // The startup worker: `db_schema` running, database initialization, its error phase, ready,
    // and only then publication on the main thread.
    let run = section("\npub(super) fn run(", "\n        .invoke_handler(");
    ordered(&run, &[
        "if !bootstrap.begin_database_initialization() { return; }",
        "super::set_startup_phase(&tracker, &paths, \"db_schema\", \"running\", None);",
        "let outcome = NativeDesktop::initialize(",
        "super::set_startup_phase(&tracker, &paths, \"db_schema\", \"error\", Some(error.clone()));",
        "super::set_startup_phase(&tracker, &paths, \"db_schema\", \"ready\", None);",
        "native.publish(&app, paths, startup, &continuation, tracker, cli_safe_mode)",
    ]);
    let failure = section("let native = match outcome {", "super::set_startup_phase(&tracker, &paths, \"db_schema\", \"ready\", None);");
    ordered(&failure, &["\"db_schema\", \"error\"", "bootstrap.fail(", "return;"]);
    for background in ["spawn_agent_bridge", "SurrealTrialWorkers::start_desktop", "root_rebind_queue_startup_recovery", "spawn_event_loop_skew_heartbeat"] {
        assert!(!run.contains(background), "{background} must not start from the startup worker itself");
    }
    // Database initialization: the store is connected and its migration verified before the
    // queue is recovered, admitted and its workers started.
    let initialize = section("\n    fn initialize(", "\n    fn publish(");
    ordered(&initialize, &[
        "first_launch::start_installed(",
        "let migration = store.verified_migration()?;",
        "sourcebook_commands::schema_step(",
        "store.prepare_desktop_worker_queue()",
        "store.desktop_prepare_legacy_queue_admission(paths)",
        // K1: the startup checks are expected before a worker can claim anything.
        "provider_start_gate::expect_startup_checks(paths);",
        "SurrealTrialWorkers::start_desktop_with_still_analysis(",
    ]);
    // Publication runs only after `db_schema` is ready; the bridge is the last surface it starts.
    let publish = section("\n    fn publish(", "\npub(super) fn run(");
    ordered(&publish, &[
        "app.manage(Arc::clone(&self.store));",
        "super::startup_background::start(",
        "app.manage(super::AppState {",
        "super::spawn_event_loop_skew_heartbeat(paths.clone());",
        "root_rebind_queue_startup_recovery(Arc::clone(&self.store), paths.clone());",
        "MIGRATION.set(self.migration)",
        "bootstrap.mark_ready();",
        "super::spawn_agent_bridge(&profile);",
    ]);
    assert!(!initialize.contains("spawn_agent_bridge"), "the bridge must not start during database initialization");
    // R4: the yt-dlp update check, offline-bundle hydration and helper verification start only
    // from publication, which runs after `db_schema` is ready, never from the startup worker or
    // database initialization, and only when background work is allowed.
    for early in [&run, &initialize] {
        assert!(!early.contains("startup_background::"), "runtime background work must wait for database readiness");
    }
    let background = include_str!("startup_background.rs").replace("\r\n", "\n");
    let start = &background[background.find("\npub(super) fn start(").unwrap()..];
    ordered(start, &[
        "if !runtime_background_work {",
        "\"skipped_headless\"",
        "return;",
        "spawn_download_engine_startup_update(paths.clone());",
        "apply_offline_bundle_if_present(paths, &resource_dir)",
        "tools::verify_trial_youtube_po_provider_installation(&verification_paths, &store)",
        "publish_provider_verification_progress(startup, paths, &progress);",
        // The helper starts early only after the verification ended and released YouTube work.
        "drop(verification_gate);",
        "if verified && youtube_sign_in_saved(paths) {",
        "tools::warm_trial_youtube_po_provider(paths, &warm_store);",
    ]);
}

/// WP-0354 MT-05: a hidden launch whose startup fails ends the process instead of idling without
/// a window or a bridge; the visible installed launch keeps its window to show the error.
#[cfg(test)]
#[test]
fn wp0354_failed_hidden_startup_exits_and_visible_startup_keeps_its_window() {
    assert_eq!(startup_failure_exit_code(Startup::Installed), None);
    for hidden in [Startup::InstalledProof, Startup::NormalCopy] {
        assert_eq!(startup_failure_exit_code(hidden), Some(1));
    }
    let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
    let start = source.find("\npub(super) fn run(").unwrap();
    let end = source[start..].find("\n        .invoke_handler(").unwrap() + start;
    let run = &source[start..end];
    // Every terminal failure of the startup worker is followed by the hidden-launch exit.
    assert_eq!(run.matches(".fail(").count(), 4);
    assert_eq!(run.matches("exit_failed_hidden_startup(").count(), 4);
    // The event loop loses the requested code, so the code is remembered and the Exit arm ends
    // the process with it after the shutdown work; the database failure also reaches stderr.
    assert_eq!(failed_startup_exit_code(), None);
    let exit_arm = &source[source.find("if matches!(event, tauri::RunEvent::Exit) {").unwrap()..];
    let cleanup = exit_arm.find("super::cleanup_agent_bridge_files();").unwrap();
    let exit = exit_arm.find("std::process::exit(code);").unwrap();
    assert!(cleanup < exit, "the process exit must follow the shutdown work");
    let failure = &run[run.find("let native = match outcome {").unwrap()..];
    assert!(failure.find("eprintln!(\"VoxVulgi startup failed: {error}\");").unwrap() < failure.find("\"db_schema\", \"error\"").unwrap());
}

/// WP-0359 (A16): the Sourcebook schema step runs in the database-ready phase outside the queue
/// block, so Safe Mode (no queue) defines the Sourcebook tables too.
#[cfg(test)]
#[test]
fn wp0359_sourcebook_schema_step_runs_outside_the_queue_block() {
    let source = include_str!("surreal_desktop_mode.rs").replace("
", "
");
    let initialize = &source[source.find("
    fn initialize(").unwrap()..source.find("
    fn publish(").unwrap()];
    let schema = initialize.find("let sourcebook = sourcebook_commands::schema_step(&store, paths, startup)?;").expect("schema step call");
    let auto_retry = initialize.find("store.prepare_auto_retry()").unwrap();
    let queue = initialize.find("let queue = if run_queue {").unwrap();
    assert!(auto_retry < schema && schema < queue, "after prepare_auto_retry, before the queue block");
    assert_eq!(initialize.matches("sourcebook_commands::schema_step(").count(), 1);
    // Publication manages the host after the store and starts only its file-reading mirror thread.
    let publish = &source[source.find("
    fn publish(").unwrap()..source.find("
pub(super) fn run(").unwrap()];
    let store = publish.find("app.manage(Arc::clone(&self.store));").unwrap();
    let host = publish.find("app.manage(Arc::clone(&self.sourcebook));").unwrap();
    let background = publish.find("self.sourcebook.start_background();").unwrap();
    let bridge = publish.find("super::spawn_agent_bridge(&profile);").unwrap();
    assert!(store < host && host < background && background < bridge);
    // The four window commands exist only for the main webview (main_window_commands).
    let handler = &source[source.find(".invoke_handler(main_window_commands(tauri::generate_handler![").unwrap()..];
    for command in ["sourcebook_commands::sourcebook_invoke", "sourcebook_commands::sourcebook_data_dir_status",
        "sourcebook_commands::sourcebook_data_dir_set", "sourcebook_commands::sourcebook_data_dir_use_default"] {
        assert!(handler[..handler.find("]))").unwrap()].contains(command), "{command}");
    }
}

/// WP-0359 (A17, VV-DBRUNTIME-005): the Exit arm stops Sourcebook after the queue workers and
/// before the owned SurrealDB server.
#[cfg(test)]
#[test]
fn wp0359_exit_arm_stops_sourcebook_before_the_store() {
    let source = include_str!("surreal_desktop_mode.rs").replace("
", "
");
    let exit_arm = &source[source.find("if matches!(event, tauri::RunEvent::Exit) {").unwrap()..];
    let queue = exit_arm.find("queue.workers.stop();").unwrap();
    let sourcebook = exit_arm.find("sourcebook_commands::shutdown(app, Duration::from_secs(2));").unwrap();
    let store = exit_arm.find("runtime.shutdown()").unwrap();
    assert!(queue < sourcebook && sourcebook < store);
}

/// WP-0367 (A33): the installed startups refuse the fixture flag by their existing rules; a malformed list is refused.
#[cfg(test)]
#[test]
fn wp0367_fixture_flag_refused_on_installed_profiles() {
    let flag = "--surreal-sourcebook-fixture-origins=http://127.0.0.1:5000/".to_owned();
    let refused = |args: Vec<String>, startup| run(&args, startup).unwrap_err().to_string();
    assert_eq!(refused(vec!["voxvulgi.exe".into(), flag.clone()], Startup::Installed), "Installed SurrealDB startup does not accept test-profile options");
    assert_eq!(refused(vec!["voxvulgi.exe".into(), INSTALLED_PROOF_FLAG.into(), flag.clone()], Startup::InstalledProof),
        "Installed-profile proof accepts only its explicit isolated launch flag");
    let parsed = |list: &str| sourcebook_fixture_origins(&["voxvulgi.exe".into(), "--agent-headless".into(), format!("--surreal-sourcebook-fixture-origins={list}")]);
    for bad in ["", "http://127.0.0.2:5000/", "http://127.0.0.1:0/", "http://127.0.0.1:5000", "http://127.0.0.1:7/,http://127.0.0.1:7/", "http://127.0.0.1:1/,http://127.0.0.1:2/,http://127.0.0.1:3/,http://127.0.0.1:4/,http://127.0.0.1:5/"] {
        assert_eq!(parsed(bad).unwrap_err(), "Sourcebook fixture origins must be 1 to 4 different http://127.0.0.1:<port>/ origins.", "{bad}");
    }
    assert!(parsed("http://127.0.0.1:5000/,http://127.0.0.1:5001/").unwrap().len() == 2 && sourcebook_fixture_origins(&["voxvulgi.exe".into()]).unwrap().is_empty());
    let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
    let run = &source[source.find("\npub(super) fn run(").unwrap()..];
    assert!(run.find("let fixture_origins = sourcebook_fixture_origins(args)?;").unwrap() < run.find("tauri::generate_context!()").unwrap());
}

/// WP-0367 (A39, decision startup-order): the fetch ports are installed after the schema step, before the queue block.
#[cfg(test)]
#[test]
fn wp0367_install_between_schema_step_and_queue() {
    let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
    let initialize = &source[source.find("\n    fn initialize(").unwrap()..source.find("\n    fn publish(").unwrap()];
    let at = |marker: &str| initialize.find(marker).unwrap_or_else(|| panic!("missing {marker}"));
    assert!(at("let sourcebook = sourcebook_commands::schema_step(&store, paths, startup)?;") < at("let fetch_info = sourcebook_commands::install_fetch(&sourcebook, fixture_origins);"));
    assert!(at("sourcebook_commands::install_fetch(") < at("let queue = if run_queue {"));
    assert_eq!(initialize.matches("sourcebook_commands::install_fetch(").count(), 1);
}

