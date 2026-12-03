// WP-0353 command parity (library). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.

const LIBRARY_THUMBNAIL_BATCH_MAX_IDS: usize = 24;
const LIBRARY_THUMBNAIL_BATCH_DEADLINE: Duration = Duration::from_secs(3);
static LIBRARY_THUMBNAIL_BATCHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// At most two thumbnail batches run at once; the slot is held until the blocking worker ends,
/// also when its request already timed out.
struct LibraryThumbnailBatchPermit;

impl LibraryThumbnailBatchPermit {
    fn acquire() -> Option<Self> {
        use std::sync::atomic::Ordering;
        LIBRARY_THUMBNAIL_BATCHES
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| (active < 2).then_some(active + 1))
            .ok().map(|_| Self)
    }
}

impl Drop for LibraryThumbnailBatchPermit {
    fn drop(&mut self) {
        LIBRARY_THUMBNAIL_BATCHES.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[derive(serde::Serialize)]
struct LibraryThumbnailRow {
    subscription_id: String,
    item_id: Option<String>,
    thumbnail_data_url: Option<String>,
    status: voxvulgi_engine::subscription_thumbnails::ThumbnailStatus,
}

fn library_thumbnail_outcomes(
    ids: Vec<String>, status: voxvulgi_engine::subscription_thumbnails::ThumbnailStatus,
) -> Vec<LibraryThumbnailRow> {
    ids.into_iter().map(|subscription_id| LibraryThumbnailRow {
        subscription_id, item_id: None, thumbnail_data_url: None, status: status.clone(),
    }).collect()
}

fn library_base64(bytes: Vec<u8>) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
}

#[tauri::command]
async fn library_youtube_single_history(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, limit: usize, offset: usize,
    query: Option<String>, direction: Option<String>,
) -> Result<library::YoutubeSingleHistoryPage, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_youtube_single_history");
    query_store(state, move |store| {
        store.desktop_youtube_single_history(limit, offset, query.as_deref(), direction.as_deref())
    }).await
}

#[tauri::command]
async fn library_youtube_single_unclassified_total(state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>) -> Result<usize, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_youtube_single_unclassified_total");
    query_store(state, SurrealTrial::desktop_youtube_single_unclassified_total).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn library_thumbnail_data_url(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    item_id: Option<String>, itemId: Option<String>,
) -> Result<Option<String>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_thumbnail_data_url");
    let item_id = item_id.or(itemId).map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
        .ok_or_else(|| "missing required key itemId".to_string())?;
    // Only the installed profile may open media outside the profile folder (NAS library);
    // rehearsal, copy and proof profiles stay inside their own folder.
    let external_media = *app.state::<Startup>().inner() == Startup::Installed;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        let Some(path) = store.desktop_ensure_thumbnail_path(&paths, &item_id, external_media)? else {
            return Ok(None);
        };
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        Ok(Some(format!("data:{};base64,{}", super::mime_from_path(&path), library_base64(bytes))))
    }).await
}

#[tauri::command]
async fn youtube_subscriptions_thumbnail_batch(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, subscription_ids: Vec<String>,
) -> Result<Vec<LibraryThumbnailRow>, String> {
    use std::time::Instant;
    use voxvulgi_engine::subscription_thumbnails::{self, ThumbnailStatus};

    let ids = subscription_thumbnails::normalized_ids(&subscription_ids, LIBRARY_THUMBNAIL_BATCH_MAX_IDS)
        .map_err(|error| error.to_string())?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let Some(permit) = LibraryThumbnailBatchPermit::acquire() else {
        return Ok(library_thumbnail_outcomes(ids, ThumbnailStatus::Busy));
    };
    let store = Arc::clone(&state);
    let paths = paths.inner().clone();
    let fallback_ids = ids.clone();
    let deadline = Instant::now() + LIBRARY_THUMBNAIL_BATCH_DEADLINE;
    let task = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        if Instant::now() >= deadline {
            return Ok(library_thumbnail_outcomes(ids, ThumbnailStatus::TimedOut));
        }
        let projection = store.desktop_subscription_thumbnail_projection(&ids)?;
        Ok(subscription_thumbnails::read_cached(&paths, projection, deadline).into_iter()
            .map(|row| LibraryThumbnailRow {
                subscription_id: row.subscription_id,
                item_id: row.item_id,
                status: row.status,
                thumbnail_data_url: row.bytes
                    .map(|bytes| format!("data:image/jpeg;base64,{}", library_base64(bytes))),
            }).collect())
    });
    match tokio::time::timeout(LIBRARY_THUMBNAIL_BATCH_DEADLINE, task).await {
        Ok(result) => result.map_err(|error| error.to_string())?,
        Err(_) => Ok(library_thumbnail_outcomes(fallback_ids, ThumbnailStatus::TimedOut)),
    }
}

#[tauri::command]
async fn video_libraries_upsert(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, library: voxvulgi_engine::video_libraries::VideoLibraryUpsert,
) -> Result<VideoLibraryRow, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "video_libraries_upsert");
    query_store(state, move |store| store.desktop_upsert_video_library(library)).await
}

#[tauri::command]
async fn video_libraries_set_active(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<VideoLibraryRow, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "video_libraries_set_active");
    query_store(state, move |store| store.desktop_set_active_video_library(&id)).await
}

#[tauri::command]
async fn video_libraries_remove(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, id: String,
) -> Result<Vec<VideoLibraryRow>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_remove_video_library(&paths, &id)).await
}

#[tauri::command]
async fn youtube_subscriptions_export_json(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, out_path: String,
) -> Result<subscriptions::YoutubeSubscriptionsExportSummary, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_export_youtube_subscriptions_json(&paths, Path::new(&out_path))
    }).await
}

#[tauri::command]
async fn youtube_subscriptions_import_json(
    state: State<'_, Arc<SurrealTrial>>, in_path: String,
) -> Result<subscriptions::YoutubeSubscriptionsImportSummary, String> {
    query_store(state, move |store| store.desktop_import_youtube_subscriptions_json(Path::new(&in_path))).await
}

#[tauri::command]
async fn subscriptions_export_now(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
) -> Result<subscriptions::SubscriptionsExportReceipt, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_export_subscriptions_snapshot(&paths)).await
}

#[tauri::command]
async fn youtube_subscription_videos(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, subscription_id: String, limit: usize,
) -> Result<subscriptions::YoutubeSubscriptionVideos, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "youtube_subscription_videos");
    query_store(state, move |store| store.desktop_youtube_subscription_videos(&subscription_id, limit)).await
}

#[tauri::command]
async fn library_list_youtube_video_candidates(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, limit: usize, offset: usize,
) -> Result<Vec<library::LibraryItem>, String> {
    let _timer = super::InvokeTimer::start(paths.inner().clone(), "library_list_youtube_video_candidates");
    query_store(state, move |store| store.desktop_list_youtube_video_candidates(limit, offset)).await
}
