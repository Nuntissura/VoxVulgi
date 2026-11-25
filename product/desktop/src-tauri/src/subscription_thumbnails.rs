use crate::AppState;
use base64::Engine;
use serde::Serialize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::State;
use voxvulgi_engine::subscription_thumbnails::{self, ThumbnailStatus};

#[cfg(not(feature = "surreal_desktop_build"))]
const MAX_VISIBLE_IDS: usize = 24;
#[cfg(not(feature = "surreal_desktop_build"))]
const DEADLINE: Duration = Duration::from_secs(3);
#[cfg(not(feature = "surreal_desktop_build"))]
static ACTIVE_BATCHES: AtomicUsize = AtomicUsize::new(0);
#[cfg(not(feature = "surreal_desktop_build"))]
struct BatchPermit;
#[cfg(not(feature = "surreal_desktop_build"))]
impl BatchPermit {
    #[cfg(not(feature = "surreal_desktop_build"))]
    fn acquire() -> Option<Self> {
        ACTIVE_BATCHES
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}
#[cfg(not(feature = "surreal_desktop_build"))]
impl Drop for BatchPermit {
    fn drop(&mut self) {
        ACTIVE_BATCHES.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[derive(Serialize)]
pub(crate) struct ThumbnailRow {
    subscription_id: String,
    item_id: Option<String>,
    thumbnail_data_url: Option<String>,
    status: ThumbnailStatus,
}
#[cfg(not(feature = "surreal_desktop_build"))]
fn outcomes(ids: Vec<String>, status: ThumbnailStatus) -> Vec<ThumbnailRow> {
    ids.into_iter()
        .map(|subscription_id| ThumbnailRow {
            subscription_id,
            item_id: None,
            thumbnail_data_url: None,
            status: status.clone(),
        })
        .collect()
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
pub(crate) async fn youtube_subscriptions_thumbnail_batch(
    state: State<'_, AppState>,
    subscription_ids: Vec<String>,
) -> Result<Vec<ThumbnailRow>, String> {
    let ids = subscription_thumbnails::normalized_ids(&subscription_ids, MAX_VISIBLE_IDS)
        .map_err(|e| e.to_string())?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let Some(permit) = BatchPermit::acquire() else {
        return Ok(outcomes(ids, ThumbnailStatus::Busy));
    };
    let Ok(projection_permit) = crate::library_query_rows::LIBRARY_PROJECTION.try_acquire() else {
        return Ok(outcomes(ids, ThumbnailStatus::Busy));
    };
    let paths = state.paths.clone();
    let fallback_ids = ids.clone();
    let deadline = Instant::now() + DEADLINE;
    let task = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        if Instant::now() >= deadline {
            return Ok(outcomes(ids, ThumbnailStatus::TimedOut));
        }
        let projection =
            subscription_thumbnails::project(&paths, &ids).map_err(|e| e.to_string())?;
        drop(projection_permit);
        Ok(
            subscription_thumbnails::read_cached(&paths, projection, deadline)
                .into_iter()
                .map(|row| ThumbnailRow {
                    subscription_id: row.subscription_id,
                    item_id: row.item_id,
                    status: row.status,
                    thumbnail_data_url: row.bytes.map(|bytes| {
                        format!(
                            "data:image/jpeg;base64,{}",
                            base64::engine::general_purpose::STANDARD.encode(bytes)
                        )
                    }),
                })
                .collect(),
        )
    });
    match tokio::time::timeout(DEADLINE, task).await {
        Ok(result) => result.map_err(|e| e.to_string())?,
        Err(_) => Ok(outcomes(fallback_ids, ThumbnailStatus::TimedOut)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(feature = "surreal_desktop_build"))]
    #[test]
    fn admitted_batches_remain_bounded_until_owned_worker_finishes() {
        let first = BatchPermit::acquire().unwrap();
        let second = BatchPermit::acquire().unwrap();
        assert!(BatchPermit::acquire().is_none());
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _held = first;
            release_rx.recv().unwrap();
        });
        // The request may have timed out, but its detached worker still owns its slot.
        assert!(BatchPermit::acquire().is_none());
        drop(second);
        let replacement = BatchPermit::acquire().unwrap();
        assert!(BatchPermit::acquire().is_none());
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        drop(replacement);
        assert_eq!(ACTIVE_BATCHES.load(Ordering::Acquire), 0);
    }
}
