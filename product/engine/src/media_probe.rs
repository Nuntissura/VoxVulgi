//! Bounded NAS media path probe pool and its in-memory observation cache (WP-0354 MT-03).
//! Moved verbatim from `library.rs`; `library` re-exports every item so existing paths keep
//! resolving. Nothing here touches a database.
use crate::paths::AppPaths;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaPathObservation {
    Present,
    Missing,
    Unreachable,
    Slow,
}

#[derive(Debug, Clone, Default)]
pub struct MediaProbeCausalEnvelope {
    pub request_id: Option<String>,
    pub span_id: Option<String>,
    pub incident_id: Option<String>,
}

pub(crate) const MEDIA_PATH_OBSERVATION_TTL: Duration = Duration::from_secs(30);
pub(crate) const MEDIA_PATH_OBSERVATION_TIMEOUT: Duration = Duration::from_millis(1_500);
const MEDIA_PATH_PROBE_QUEUE_CAPACITY: usize = 64;
const MEDIA_PATH_PROBE_WORKERS: usize = 4;
const MEDIA_PATH_OBSERVATION_CACHE_CAPACITY: usize = 4_096;

static MEDIA_PATH_OBSERVATIONS: OnceLock<Mutex<HashMap<String, (Instant, MediaPathObservation)>>> =
    OnceLock::new();

static MEDIA_PATH_OBSERVATION_GENERATIONS: OnceLock<Mutex<HashMap<String, (u64, Instant)>>> =
    OnceLock::new();

static MEDIA_PATH_PROBE_POOL: OnceLock<
    mpsc::SyncSender<(PathBuf, mpsc::SyncSender<MediaPathObservation>)>,
> = OnceLock::new();

fn media_path_probe_pool(
) -> &'static mpsc::SyncSender<(PathBuf, mpsc::SyncSender<MediaPathObservation>)> {
    MEDIA_PATH_PROBE_POOL.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<(
            PathBuf,
            mpsc::SyncSender<MediaPathObservation>,
        )>(MEDIA_PATH_PROBE_QUEUE_CAPACITY);
        let receiver = std::sync::Arc::new(Mutex::new(receiver));
        for index in 0..MEDIA_PATH_PROBE_WORKERS {
            let receiver = receiver.clone();
            std::thread::Builder::new()
                .name(format!("voxvulgi-media-probe-{index}"))
                .spawn(move || loop {
                    let request = receiver.lock().unwrap_or_else(|p| p.into_inner()).recv();
                    let Ok((candidate, reply)) = request else {
                        break;
                    };
                    let observation = match candidate.try_exists() {
                        Ok(true) if candidate.is_file() => MediaPathObservation::Present,
                        Ok(_) => MediaPathObservation::Missing,
                        Err(_) => MediaPathObservation::Unreachable,
                    };
                    let _ = reply.try_send(observation);
                })
                .expect("media probe worker must start");
        }
        sender
    })
}

pub(crate) fn media_path_observations() -> &'static Mutex<HashMap<String, (Instant, MediaPathObservation)>> {
    MEDIA_PATH_OBSERVATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn media_path_observation_generations() -> &'static Mutex<HashMap<String, (u64, Instant)>> {
    MEDIA_PATH_OBSERVATION_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn media_path_observation_generation(path: &str) -> u64 {
    let mut generations = media_path_observation_generations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((generation, touched_at)) = generations.get_mut(path) else {
        return 0;
    };
    *touched_at = Instant::now();
    *generation
}

fn bound_media_path_observation_generations(
    generations: &mut HashMap<String, (u64, Instant)>,
    incoming_path: &str,
) {
    if !generations.contains_key(incoming_path)
        && generations.len() >= MEDIA_PATH_OBSERVATION_CACHE_CAPACITY
    {
        if let Some(oldest) = generations
            .iter()
            .min_by_key(|(_, (_, touched_at))| *touched_at)
            .map(|(path, _)| path.clone())
        {
            generations.remove(&oldest);
        }
    }
}

pub(crate) fn cache_media_path_observation(path: &str, observation: MediaPathObservation) {
    let mut cache = media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !cache.contains_key(path) && cache.len() >= MEDIA_PATH_OBSERVATION_CACHE_CAPACITY {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (observed_at, _))| *observed_at)
            .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
            media_path_observation_generations()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&oldest);
        }
    }
    cache.insert(path.to_string(), (Instant::now(), observation));
}

// WP-0320: the fresh probe is never cached (see `observe_media_path_fresh`); NAS probe load is
// bounded by the persisted observation refresh interval in `commit_media_path_observation_if_current`.
// Thread-local (not a shared global) so parallel `cargo test` threads cannot inflate each
// other's dispatch counts; each `#[test]` runs on its own thread.
#[cfg(test)]
thread_local! {
    static MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn probe_media_path_read_only(candidate: PathBuf) -> MediaPathObservation {
    #[cfg(test)]
    MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT.with(|count| count.set(count.get() + 1));
    let (sender, receiver) = mpsc::sync_channel(1);
    match media_path_probe_pool().try_send((candidate, sender)) {
        Ok(()) => media_path_observation_from_probe_receive(
            receiver.recv_timeout(MEDIA_PATH_OBSERVATION_TIMEOUT),
        ),
        Err(mpsc::TrySendError::Full(_)) => MediaPathObservation::Slow,
        Err(mpsc::TrySendError::Disconnected(_)) => MediaPathObservation::Unreachable,
    }
}

pub(crate) fn media_path_observation_from_probe_receive(
    result: std::result::Result<MediaPathObservation, mpsc::RecvTimeoutError>,
) -> MediaPathObservation {
    match result {
        Ok(observation) => observation,
        Err(mpsc::RecvTimeoutError::Timeout) => MediaPathObservation::Slow,
        Err(mpsc::RecvTimeoutError::Disconnected) => MediaPathObservation::Unreachable,
    }
}

pub(crate) fn emit_media_path_probe_completed(
    paths: &AppPaths,
    causal: Option<&MediaProbeCausalEnvelope>,
    generation: u64,
    observation: MediaPathObservation,
    source: &str,
    duration: Duration,
) {
    let result = match observation {
        MediaPathObservation::Present => "present",
        MediaPathObservation::Missing => "missing",
        MediaPathObservation::Unreachable => "unreachable",
        MediaPathObservation::Slow => "slow",
    };
    crate::diagnostics::emit_trace_event(
        paths,
        "media_path_probe_completed",
        if matches!(
            observation,
            MediaPathObservation::Unreachable | MediaPathObservation::Slow
        ) {
            "warn"
        } else {
            "info"
        },
        media_path_probe_details(causal, generation, source, Some(duration), Some(result)),
    );
}

pub(crate) fn media_path_probe_details(
    causal: Option<&MediaProbeCausalEnvelope>,
    generation: u64,
    source: &str,
    duration: Option<Duration>,
    result: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "request_id": causal.and_then(|value| value.request_id.clone()),
        "span_id": causal.and_then(|value| value.span_id.clone()),
        "incident_id": causal.and_then(|value| value.incident_id.clone()),
        "duration_ms": duration.map(|value| value.as_millis() as u64),
        "source": source,
        "generation": generation,
        "result": result,
    })
}

pub(crate) fn invalidate_media_path_observation_memory(path: &str) {
    media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(path);
    // WP-0320 MT-2: every correctness-boundary invalidation path funnels through here, so the
    // narrower fresh-probe `present` cache must be cleared alongside the general one or a caller
    // that invalidated "the" observation for `path` would still read a stale cached `Present`.
    let mut generations = media_path_observation_generations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    bound_media_path_observation_generations(&mut generations, path);
    let generation = generations
        .entry(path.to_string())
        .or_insert_with(|| (0, Instant::now()));
    generation.0 = generation.0.saturating_add(1);
    generation.1 = Instant::now();
}

pub(crate) fn invalidate_media_path_observation_rewrite_memory(old_path: &str, new_path: &str) {
    invalidate_media_path_observation_memory(old_path);
    if !old_path.eq_ignore_ascii_case(new_path) {
        invalidate_media_path_observation_memory(new_path);
    }
}

pub(crate) fn media_path_observation_from_str(value: &str) -> MediaPathObservation {
    match value {
        "present" => MediaPathObservation::Present,
        "missing" => MediaPathObservation::Missing,
        "slow" => MediaPathObservation::Slow,
        _ => MediaPathObservation::Unreachable,
    }
}

// Explicitly `#[cfg(test)]`-gated (not relying on enclosing `mod tests`, which closes above this
// point in the file) so a plain, non-test `cargo check`/build does not try to resolve the
// `#[cfg(test)]`-gated `MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT` thread-local.
#[cfg(test)]
pub(crate) fn media_path_fresh_probe_dispatch_count() -> u64 {
    MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT.with(|count| count.get())
}

#[test]
fn media_observation_cache_is_bounded_and_evicts_oldest_entry() {
    let mut cache = media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.clear();
    drop(cache);
    for index in 0..=MEDIA_PATH_OBSERVATION_CACHE_CAPACITY {
        cache_media_path_observation(
            &format!("bounded-observation-{index}"),
            MediaPathObservation::Missing,
        );
    }
    let cache = media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert_eq!(cache.len(), MEDIA_PATH_OBSERVATION_CACHE_CAPACITY);
    assert!(!cache.contains_key("bounded-observation-0"));
    assert!(cache.contains_key(&format!(
        "bounded-observation-{MEDIA_PATH_OBSERVATION_CACHE_CAPACITY}"
    )));
}

#[test]
fn media_observation_generation_map_is_bounded_beyond_4096_paths() {
    let mut generations = media_path_observation_generations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    generations.clear();
    for index in 0..=(MEDIA_PATH_OBSERVATION_CACHE_CAPACITY + 64) {
        let path = format!("bounded-generation-{index}");
        bound_media_path_observation_generations(&mut generations, &path);
        generations.insert(path, (index as u64, Instant::now()));
    }
    assert_eq!(generations.len(), MEDIA_PATH_OBSERVATION_CACHE_CAPACITY);
    assert!(!generations.contains_key("bounded-generation-0"));
    assert!(generations.contains_key(&format!(
        "bounded-generation-{}",
        MEDIA_PATH_OBSERVATION_CACHE_CAPACITY + 64
    )));
}

#[test]
fn nas_probe_receipt_preserves_causal_envelope_generation_source_duration_and_result() {
    let causal = MediaProbeCausalEnvelope {
        request_id: Some("request-fixture".into()),
        span_id: Some("span-fixture".into()),
        incident_id: Some("incident-fixture".into()),
    };
    let details = media_path_probe_details(
        Some(&causal),
        17,
        "nas_bounded_worker_pool",
        Some(Duration::from_millis(23)),
        Some("unreachable"),
    );
    assert_eq!(details["request_id"], "request-fixture");
    assert_eq!(details["span_id"], "span-fixture");
    assert_eq!(details["incident_id"], "incident-fixture");
    assert_eq!(details["generation"], 17);
    assert_eq!(details["duration_ms"], 23);
    assert_eq!(details["source"], "nas_bounded_worker_pool");
    assert_eq!(details["result"], "unreachable");
}

// WP-0354 MT-03 N0: pins the NAS media probe pool limits so they cannot change silently when
// the pool is extracted from this module.
#[cfg(test)]
#[test]
fn media_observation_probe_pool_constants_are_pinned() {
    assert_eq!(MEDIA_PATH_OBSERVATION_TTL, Duration::from_secs(30));
    assert_eq!(MEDIA_PATH_OBSERVATION_TIMEOUT, Duration::from_millis(1_500));
    assert_eq!(MEDIA_PATH_PROBE_QUEUE_CAPACITY, 64);
    assert_eq!(MEDIA_PATH_PROBE_WORKERS, 4);
    assert_eq!(MEDIA_PATH_OBSERVATION_CACHE_CAPACITY, 4_096);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_probe_receive_timeout_is_slow_and_disconnect_is_unreachable() {
        assert_eq!(
            media_path_observation_from_probe_receive(Ok(MediaPathObservation::Present)),
            MediaPathObservation::Present
        );
        assert_eq!(
            media_path_observation_from_probe_receive(Err(mpsc::RecvTimeoutError::Timeout)),
            MediaPathObservation::Slow
        );
        assert_eq!(
            media_path_observation_from_probe_receive(Err(mpsc::RecvTimeoutError::Disconnected)),
            MediaPathObservation::Unreachable
        );
    }

    #[test]
    fn media_probe_read_only_reports_present_for_a_file_and_missing_for_an_absent_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let present = dir.path().join("probe_present.mkv");
        std::fs::write(&present, b"fixture").expect("write fixture");
        assert_eq!(
            probe_media_path_read_only(present),
            MediaPathObservation::Present
        );
        assert_eq!(
            probe_media_path_read_only(dir.path().join("probe_absent.mkv")),
            MediaPathObservation::Missing
        );
    }

    // WP-0354: the SQLite library tests (invalidation forces refresh, late probe commit, relocate
    // invalidation) reached these two functions through the database. Their in-memory contract:
    #[test]
    fn media_probe_invalidation_drops_the_cached_observation_and_advances_the_generation() {
        let path = format!("wp0354-invalidate-{}", std::process::id());
        cache_media_path_observation(&path, MediaPathObservation::Present);
        assert!(media_path_observations().lock().unwrap().contains_key(&path));
        let before = media_path_observation_generation(&path);
        invalidate_media_path_observation_memory(&path);
        assert!(!media_path_observations().lock().unwrap().contains_key(&path));
        assert_eq!(media_path_observation_generation(&path), before + 1);
    }

    #[test]
    fn media_probe_rewrite_invalidation_covers_the_old_and_the_new_path_once_each() {
        let old = format!("wp0354-rewrite-old-{}", std::process::id());
        let new = format!("wp0354-rewrite-new-{}", std::process::id());
        for path in [&old, &new] {
            cache_media_path_observation(path, MediaPathObservation::Present);
        }
        let (old_before, new_before) = (media_path_observation_generation(&old), media_path_observation_generation(&new));
        invalidate_media_path_observation_rewrite_memory(&old, &new);
        assert_eq!(media_path_observation_generation(&old), old_before + 1);
        assert_eq!(media_path_observation_generation(&new), new_before + 1);
        let cache = media_path_observations().lock().unwrap();
        assert!(!cache.contains_key(&old) && !cache.contains_key(&new));
        drop(cache);
        // A rewrite that only changes letter case is one path and is invalidated once.
        let same = old.to_uppercase();
        let before = media_path_observation_generation(&old);
        invalidate_media_path_observation_rewrite_memory(&old, &same);
        assert_eq!(media_path_observation_generation(&old), before + 1);
        assert_eq!(media_path_observation_generation(&same), 0);
    }
}
